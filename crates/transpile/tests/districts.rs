//! A source split into two districts (contracts 12.3): the testkit's town
//! placed on two maps, each reference on the district owning it, with an
//! actor in each district and a travel package whose target lies across
//! the seam. Without a presence copy on the far district the package's
//! place is dropped; with one, the place is kept, every program loads under
//! the engine's word set with no stack-model finding, and each district map
//! gets its own map script and attachments.

mod support;

use std::collections::BTreeSet;

use support::{assert_program_ok, local_id, town_pid};
use transpile::ir::{
    Anchor, BaseFiles, Module, PlacedKind, PlacedObject, Runner, SimConfig, SimSlice, WalkMask,
};
use transpile::lowered::LowerFacts;
use transpile::testkit::{self, forms::*, key};

const WEST: &str = "tstwa";
const EAST: &str = "tstwb";

/// The town on two districts: the door (the guard's travel target) and the
/// raider east, everything else west; with `copy`, the map stage's hidden
/// presence copy of the guard on the east district.
fn split(copy: bool) -> SimSlice {
    let mut slice = testkit::slice(false);
    let east = |o: &PlacedObject| {
        o.reference
            .as_ref()
            .is_some_and(|r| *r == key(R_DOOR) || *r == key(R_RAIDER))
    };
    for o in &mut slice.placement.objects {
        if east(o) {
            o.map = EAST.into();
            o.map_number = 2;
        } else {
            o.map = WEST.into();
            o.map_number = 1;
        }
    }
    if copy {
        slice.placement.objects.push(PlacedObject {
            map: EAST.into(),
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
    slice.walkable = [(WEST.to_owned(), mask.clone()), (EAST.to_owned(), mask)]
        .into_iter()
        .collect::<std::collections::BTreeMap<String, Vec<WalkMask>>>();
    slice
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

#[test]
fn a_travel_target_across_the_seam_needs_a_copy_there() {
    let m = module(&split(false));
    let guard = &m.runs[&key(GUARD)];
    let slot = &guard.slots[0];
    assert!(slot.places.is_empty(), "{:?}", slot.places);
    assert_eq!(slot.runner, Runner::Wait);
    assert!(guard.presence.is_empty(), "one map holds the guard");
    // The mayor's sandbox is on its own district.
    let mayor = &m.runs[&key(MAYOR)];
    assert_eq!(mayor.slots[0].places[0].map, WEST);
}

#[test]
fn with_a_presence_copy_the_package_crosses_and_both_districts_lower() {
    let slice = split(true);
    let m = module(&slice);
    let guard = &m.runs[&key(GUARD)];
    let slot = &guard.slots[0];
    assert_eq!(slot.runner, Runner::Travel);
    let [place] = slot.places.as_slice() else {
        panic!("{:?}", slot.places)
    };
    assert_eq!(place.map, EAST, "the target's district");
    // The target is a door: the place beside it (contracts 14.180).
    let beside = transpile::ir::HexAt {
        elevation: 0,
        hex: 9_806,
    };
    assert_eq!(place.anchor, Anchor::Hex(beside));
    assert_eq!(guard.presence, vec![WEST.to_owned(), EAST.to_owned()]);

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
    // A map script and attachments on each district; the guard's program
    // on both (the guard west, its copy east).
    let maps: BTreeSet<&str> = out.plan.maps.iter().map(|p| p.map.as_str()).collect();
    assert_eq!(maps, [WEST, EAST].into());
    for plan in &out.plan.maps {
        assert!(plan.map_script.is_some(), "{} has no map script", plan.map);
        assert!(
            !plan.attachments.is_empty(),
            "{} has no attachment",
            plan.map
        );
    }
    let guard_program = out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "critter" && p.owner.contains(&format!("{:06x}", GUARD)))
        .expect("the guard's program");
    let on = |map: &str| {
        out.plan
            .maps
            .iter()
            .find(|p| p.map == map)
            .unwrap()
            .attachments
            .iter()
            .any(|a| a.script_index == guard_program.row)
    };
    assert!(on(WEST) && on(EAST));
    // Each reference has one slot: no reference is placed on both.
    assert!(
        out.lowered
            .diagnostics
            .iter()
            .all(|d| !d.message.contains("maps ("))
    );
}

#[test]
fn a_reference_listed_on_two_districts_is_reported() {
    let mut slice = split(false);
    let mut twin = slice
        .placement
        .objects
        .iter()
        .find(|o| o.reference == Some(key(R_TERMINAL)))
        .unwrap()
        .clone();
    twin.map = EAST.into();
    twin.map_number = 2;
    twin.object_id = Some(77);
    slice.placement.objects.push(twin);
    slice.placement.sort();
    let m = module(&slice);
    let out = transpile::lower_layer(
        &m,
        &facts(&slice),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    assert!(
        out.lowered
            .diagnostics
            .iter()
            .any(|d| d.message.contains("placed on 2 maps")),
        "{:?}",
        out.lowered.diagnostics
    );
}

/// Contracts 14.95: a copy that finds no slot would stay hidden for good, so
/// the build names it with the reason.
#[test]
fn a_copy_that_finds_no_slot_is_named() {
    let lost = |change: &dyn Fn(&mut PlacedObject)| {
        let mut slice = split(true);
        let copies = slice.placement.objects.iter_mut().filter(|o| o.presence);
        copies.for_each(change);
        let m = module(&slice);
        transpile::package_bus::lost_copies(&m, &facts(&slice))
    };
    assert_eq!(lost(&|_| ()), [""; 0], "the guard's copy is shown");
    let nameless = lost(&|o| o.base = None);
    let [line] = nameless.as_slice() else {
        panic!("{nameless:?}")
    };
    assert!(line.contains(&key(R_GUARD).to_string()), "{line}");
    assert!(line.contains(EAST) && line.contains("hex 10030"), "{line}");
    assert!(line.contains("does not say of what base"), "{line}");
    let bare = lost(&|o| o.base = Some(key(0xfff)));
    assert_eq!(bare.len(), 1);
    assert!(bare[0].contains("no program"), "{}", bare[0]);
}
