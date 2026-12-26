//! A town-map hub's pockets (contracts 12.6): the testkit's town placed on
//! two pocket maps of one exterior, each reference on the pocket owning its
//! level, an actor on each (the guard below, the raider above), and the
//! guard's travel package whose target (the door) is on the upper pocket,
//! across a former ramp. The ramp is a town-map exit on both pockets,
//! listed in `SimSlice::exits` with a `hub:` key. The guard walks to the
//! exit and vanishes there while its package holds; with a presence copy
//! above, the presence rows decide (spec 7.6): the guard walks to the
//! nearest way up and hides, the copy shows itself at the upper end of the
//! ramp and walks to the door, and when the package ends the copy walks
//! back to the ramp and hides while the guard shows again where it left.
//! Every program loads under the engine's word set with no stack-model
//! finding (and runs in the VM), and each pocket gets its own map script and
//! attachments.

mod support;

use std::collections::{BTreeMap, BTreeSet};

use support::{Event, Instance, Obj, World, assert_program_ok, local_id, town_pid};
use transpile::ir::{
    Anchor, BaseFiles, FormKey, HexAt, Module, PlacedKind, PlacedObject, Runner, SimConfig,
    SimSlice, WalkMask,
};
use transpile::lowered::LowerFacts;
use transpile::packages::{HUB_EXIT_PREFIX, HUB_EXIT_RADIUS};
use transpile::testkit::{self, forms::*, key};

const GROUND: &str = "tstpa";
const UPPER: &str = "tstpb";

/// The town on two pockets: the door and the raider on the upper pocket,
/// everything else on the ground; the ramp's exit on each; with `copy`,
/// the map stage's hidden presence copy of the guard above.
fn pockets(copy: bool) -> (SimSlice, HexAt) {
    let mut slice = testkit::slice(false);
    let upper = |o: &PlacedObject| {
        o.reference
            .as_ref()
            .is_some_and(|r| *r == key(R_DOOR) || *r == key(R_RAIDER))
    };
    for o in &mut slice.placement.objects {
        if upper(o) {
            o.map = UPPER.into();
            o.map_number = 2;
        } else {
            o.map = GROUND.into();
            o.map_number = 1;
        }
    }
    if copy {
        slice.placement.objects.push(PlacedObject {
            map: UPPER.into(),
            map_number: 2,
            elevation: 0,
            hex: 10_030,
            kind: PlacedKind::Critter,
            object_id: Some(40),
            reference: Some(key(R_GUARD)),
            base: Some(key(GUARD)),
            hidden: true,
            presence: true,
            ..PlacedObject::default()
        });
    }
    slice.placement.sort();
    let mask = slice.walkable.values().next().unwrap().clone();
    // Two grid hexes of the ramp on each side: the walkable hexes farthest
    // along the mask, so that they differ from where anyone stands.
    let hexes = mask[0].hexes.clone();
    let far = |k: usize| HexAt {
        elevation: 0,
        hex: hexes[hexes.len() - 1 - k],
    };
    let ramp = FormKey(format!("{HUB_EXIT_PREFIX}levels 0-1 #1"));
    // A teleport door's entry changes no package.
    let door = FormKey("synthetic.esm:00d0d0".into());
    slice.exits = [
        (
            GROUND.to_owned(),
            vec![
                (ramp.clone(), far(0), UPPER.to_owned()),
                (ramp.clone(), far(1), UPPER.to_owned()),
                (door, far(2), UPPER.to_owned()),
            ],
        ),
        (UPPER.to_owned(), vec![(ramp, far(3), GROUND.to_owned())]),
    ]
    .into_iter()
    .collect();
    slice.walkable = [(GROUND.to_owned(), mask.clone()), (UPPER.to_owned(), mask)]
        .into_iter()
        .collect::<BTreeMap<String, Vec<WalkMask>>>();
    (slice, far(0))
}

fn module(slice: &SimSlice) -> Module {
    let dir = tempfile::tempdir().unwrap();
    let mir = testkit::extract(dir.path(), false);
    transpile::build(&mir, slice, &SimConfig::default()).unwrap()
}

fn facts(slice: &SimSlice) -> LowerFacts {
    let mut facts = LowerFacts::of_slice(slice);
    for object in &mut facts.placement.objects {
        let base = object.base.as_ref().map(local_id).unwrap_or(0);
        object.pid = Some(town_pid(base));
    }
    facts.pids.insert(key(KEY), town_pid(KEY));
    facts
}

/// The ramp exit hex on the ground nearest the guard (the rule's choice).
fn nearest_exit(slice: &SimSlice) -> HexAt {
    let guard = slice
        .placement
        .objects
        .iter()
        .find(|o| o.reference == Some(key(R_GUARD)) && o.map == GROUND)
        .unwrap();
    slice.exits[GROUND]
        .iter()
        .filter(|(d, _, _)| d.0.starts_with(HUB_EXIT_PREFIX))
        .map(|(_, at, _)| *at)
        .min_by_key(|at| {
            (
                vault_formats::geometry::HexGrid::lattice_distance(guard.hex as i32, at.hex as i32)
                    .unwrap(),
                at.hex,
            )
        })
        .unwrap()
}

/// The way up nearest the guard below: of every entry leading up (the ramp
/// and the teleport door alike), the nearest, ties to the lower hex.
fn nearest_way_up(slice: &SimSlice) -> HexAt {
    let guard = slice
        .placement
        .objects
        .iter()
        .find(|o| o.reference == Some(key(R_GUARD)) && o.map == GROUND)
        .unwrap();
    slice.exits[GROUND]
        .iter()
        .filter(|(_, _, to)| to == UPPER)
        .map(|(_, at, _)| *at)
        .min_by_key(|at| {
            (
                vault_formats::geometry::HexGrid::lattice_distance(guard.hex as i32, at.hex as i32)
                    .unwrap(),
                at.hex,
            )
        })
        .unwrap()
}

#[test]
fn without_a_copy_the_guard_walks_to_the_ramp_exit_and_vanishes() {
    let (slice, _) = pockets(false);
    let m = module(&slice);
    let guard = &m.runs[&key(GUARD)];
    let slot = &guard.slots[0];
    assert_eq!(slot.runner, Runner::Travel, "{:?}", slot.fallback);
    let [place] = slot.places.as_slice() else {
        panic!("{:?}", slot.places)
    };
    assert_eq!(place.map, GROUND);
    assert_eq!(place.anchor, Anchor::Hex(nearest_exit(&slice)));
    assert_eq!(place.radius, HUB_EXIT_RADIUS);
    assert_eq!(place.exit_to.as_deref(), Some(UPPER));
    assert!(guard.presence.is_empty());
    // The raider stands above; the mayor's sandbox stays on the ground.
    assert_eq!(m.runs[&key(MAYOR)].slots[0].places[0].map, GROUND);
}

#[test]
fn with_a_copy_the_copy_above_takes_the_door_and_both_pockets_lower() {
    let (slice, _) = pockets(true);
    let m = module(&slice);
    let guard = &m.runs[&key(GUARD)];
    let slot = &guard.slots[0];
    assert_eq!(slot.runner, Runner::Travel);
    // With a copy the presence rows decide: no exit place below.
    let maps: Vec<&str> = slot.places.iter().map(|p| p.map.as_str()).collect();
    assert_eq!(maps, vec![UPPER]);
    // The target is a door: the place beside it (contracts 14.180).
    let beside = HexAt {
        elevation: 0,
        hex: 9_806,
    };
    assert_eq!(slot.places[0].anchor, Anchor::Hex(beside));
    assert!(slot.places[0].exit_to.is_none() && slot.places[0].arrive.is_none());
    assert_eq!(guard.presence, vec![GROUND.to_owned(), UPPER.to_owned()]);
    // Below, the package puts it elsewhere: it leaves by the nearest way
    // up. Above, it is here, arriving at the upper end of the ramp (the
    // way back home) and placed where the map stage put the copy.
    let [below, above] = slot.presence.as_slice() else {
        panic!("{:?}", slot.presence)
    };
    assert_eq!((below.map.as_str(), below.here), (GROUND, false));
    assert_eq!(below.door, Some(nearest_way_up(&slice)));
    assert_eq!((above.map.as_str(), above.here), (UPPER, true));
    assert_eq!(above.arrive, Some(slice.exits[UPPER][0].1));
    assert_eq!(above.enter.map(|at| at.hex), Some(10_030));
    // With no package: home below, the copy leaving by the ramp's top.
    let [home, away] = guard.idle.as_slice() else {
        panic!("{:?}", guard.idle)
    };
    assert!(home.here && home.door.is_none() && home.arrive.is_none());
    assert!(!away.here);
    assert_eq!(away.door, Some(slice.exits[UPPER][0].1));

    let out = transpile::lower_layer(
        &m,
        &facts(&slice),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    let ints: Vec<_> = out
        .lowered
        .files
        .iter()
        .filter(|(p, _)| p.ends_with(".int"))
        .collect();
    assert!(!ints.is_empty());
    for (path, bytes) in ints {
        assert_program_ok(path, bytes);
    }
    // A map script and attachments on each pocket; the raider's and the
    // door's programs on the upper pocket only.
    let maps: BTreeSet<&str> = out.plan.maps.iter().map(|p| p.map.as_str()).collect();
    assert_eq!(maps, [GROUND, UPPER].into());
    for plan in &out.plan.maps {
        assert!(plan.map_script.is_some(), "{} has no map script", plan.map);
        assert!(
            !plan.attachments.is_empty(),
            "{} has no attachment",
            plan.map
        );
    }
    // Deterministic.
    let again = transpile::lower_layer(
        &module(&slice),
        &facts(&slice),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    assert_eq!(again.lowered.files, out.lowered.files);
}

#[test]
fn without_hub_exits_nothing_changes() {
    // The same slice with only the teleport door's entry: the place is
    // dropped as on any other map, the guard waits.
    let (mut slice, _) = pockets(false);
    for list in slice.exits.values_mut() {
        list.retain(|(d, _, _)| !d.0.starts_with(HUB_EXIT_PREFIX));
    }
    let m = module(&slice);
    let slot = &m.runs[&key(GUARD)].slots[0];
    assert!(slot.places.is_empty());
    assert_eq!(slot.runner, Runner::Wait);
    let (mut bare, _) = pockets(false);
    bare.exits.clear();
    assert_eq!(module(&bare).runs, m.runs);
}

/// One pocket's world for the guard's program: that map's objects only.
fn world_on(
    out: &transpile::lowered::LowerOutput,
    facts: &LowerFacts,
    m: &Module,
    map: &str,
    number: i32,
) -> (World, Instance) {
    let plan = out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "critter" && p.owner.contains(&format!("{:06x}", GUARD)))
        .unwrap();
    let mut world = World::new(m.globals.len(), plan.local_vars as usize);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    world.map_index = number;
    for o in facts.placement.objects.iter().filter(|o| o.map == map) {
        world.objects.insert(
            o.object_id.unwrap_or(0) + 100,
            Obj {
                pid: o.pid.unwrap_or(0) as i32,
                hex: o.hex as i32,
                elevation: i32::from(o.elevation),
                hidden: o.hidden,
                ..Obj::default()
            },
        );
    }
    world.self_obj = facts
        .placement
        .objects
        .iter()
        .find(|o| o.map == map && o.reference == Some(key(R_GUARD)))
        .and_then(|o| o.object_id)
        .unwrap()
        + 100;
    // The map script first (it exports the slots).
    let map_plan = out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "map" && p.owner == map)
        .unwrap();
    let bytes = &out.lowered.files[&format!("scripts/{}.int", map_plan.stem)];
    let saved = world.self_obj;
    world.self_obj = 0;
    let mut map_script = Instance::load(&map_plan.stem, bytes, &mut world);
    map_script.call(&mut world, "map_enter_p_proc");
    world.self_obj = saved;
    let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let guard = Instance::load(&plan.stem, bytes, &mut world);
    (world, guard)
}

#[test]
fn in_the_vm_the_guard_vanishes_at_the_exit_and_its_copy_shows_above() {
    let (slice, _) = pockets(true);
    let m = module(&slice);
    let facts = facts(&slice);
    let out =
        transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let way_up = nearest_way_up(&slice);
    let slot = &m.runs[&key(GUARD)].slots[0];
    let arrive = slot.presence[1].arrive.unwrap();
    let top = slice.exits[UPPER][0].1;
    let tick = |world: &mut World, guard: &mut Instance| {
        guard.call(world, "critter_p_proc");
    };

    // Home, the ground pocket (map 1). The player arrives while the
    // package does not hold (a draw of 50 or more): the guard stays.
    let (mut world, mut guard) = world_on(&out, &facts, &m, GROUND, 1);
    let me = world.self_obj;
    world.randoms.extend([90]);
    guard.call(&mut world, "map_enter_p_proc");
    assert!(!world.objects[&me].hidden);
    // The package holds (a draw under 50) at the next evaluation: the
    // guard walks to the way up, still shown.
    world.game_time += 300;
    world.randoms.extend([10]);
    tick(&mut world, &mut guard);
    assert!(
        world.transcript.contains(&Event::Move(way_up.hex as i32)),
        "walks to the way up: {:?}",
        world.transcript
    );
    assert!(!world.objects[&me].hidden);
    // Arrived: hidden there, and stays so.
    world.objects.get_mut(&me).unwrap().hex = way_up.hex as i32;
    tick(&mut world, &mut guard);
    assert!(world.objects[&me].hidden, "vanishes at the exit");
    world.transcript.clear();
    tick(&mut world, &mut guard);
    assert!(world.objects[&me].hidden);
    assert!(!world.transcript.iter().any(|e| matches!(e, Event::Move(_))));
    // The package ends (a draw of 50 or more at the next evaluation): shown
    // again where it left, its routine resumed.
    world.game_time += 300;
    world.randoms.extend([90]);
    tick(&mut world, &mut guard);
    assert!(!world.objects[&me].hidden, "visible again at home");
    assert_eq!(world.objects[&me].hex, way_up.hex as i32, "on the exit");

    // The far end, the upper pocket (map 2): the hidden copy. The player is
    // there before the package holds: it stays hidden, put at the ramp's
    // top.
    let (mut world, mut copy) = world_on(&out, &facts, &m, UPPER, 2);
    let me = world.self_obj;
    assert!(world.objects[&me].hidden, "the map stage writes it hidden");
    world.randoms.extend([90]);
    copy.call(&mut world, "map_enter_p_proc");
    assert!(world.objects[&me].hidden);
    // The package starts while the player watches: it shows at the ramp's
    // top and walks on to the door.
    world.game_time += 300;
    world.randoms.extend([10]);
    world.objects.get_mut(&me).unwrap().hex = 1234;
    tick(&mut world, &mut copy);
    assert!(!world.objects[&me].hidden, "shown while the package holds");
    assert_eq!(
        world.objects[&me].hex, arrive.hex as i32,
        "at the ramp's top"
    );
    assert!(
        world.transcript.iter().any(|e| matches!(e, Event::Move(_))),
        "walks on to the door"
    );
    // It ends: back to the ramp's top, then hidden there.
    world.transcript.clear();
    world.objects.get_mut(&me).unwrap().hex = 1234;
    world.game_time += 300;
    world.randoms.extend([90]);
    tick(&mut world, &mut copy);
    assert!(!world.objects[&me].hidden, "walks out first");
    assert!(world.transcript.contains(&Event::Move(top.hex as i32)));
    world.objects.get_mut(&me).unwrap().hex = top.hex as i32;
    tick(&mut world, &mut copy);
    assert!(world.objects[&me].hidden, "hidden when it ends");
}
