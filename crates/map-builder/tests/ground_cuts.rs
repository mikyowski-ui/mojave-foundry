//! People's places never cut a floor's walkable ground in two (contracts 14.136).

mod common;

use std::collections::{BTreeSet, VecDeque};

use common::scenes::full_base;
use common::*;
use map_builder::{CutVerdict, build_map, classify_ground_cut, cuts_ground, walk};

fn connected_components(walkable: &[bool], taken: &BTreeSet<i32>) -> usize {
    let free = |h: i32| (0..40_000).contains(&h) && walkable[h as usize] && !taken.contains(&h);
    let mut seen = vec![false; 40_000];
    let mut count = 0;
    for start in 0..40_000i32 {
        if !free(start) || seen[start as usize] {
            continue;
        }
        count += 1;
        seen[start as usize] = true;
        let mut queue = VecDeque::from([start]);
        while let Some(cur) = queue.pop_front() {
            for next in walk::neighbours(cur) {
                if free(next) && !seen[next as usize] {
                    seen[next as usize] = true;
                    queue.push_back(next);
                }
            }
        }
    }
    count
}

fn scene_with_walkable(walk_hexes: &[i32]) -> (Scene, map_builder::walk::Frame) {
    let mut s = town();
    let frame = s.frame();
    let keep: BTreeSet<i32> = walk_hexes.iter().copied().collect();
    // Use an interior build over the exact union of squares covering walk_hexes
    // by blocking everything on the default town except `keep`.
    let mut blocked = Vec::new();
    for h in 0..40_000i32 {
        if !keep.contains(&h) {
            blocked.push(h);
        }
    }
    s.placements.clear();
    s.blocked = blocked;
    s.options.reconnect = false;
    s.options.close_unreached = false;
    s.options.coverage_bridges = false;
    s.base = full_base();
    s.critter_art = vec![sprite_set("townsman", 1)];
    (s, frame)
}

fn room_hexes(r0: i32, r1: i32, c0: i32, c1: i32) -> Vec<i32> {
    let mut out = Vec::new();
    for r in r0..=r1 {
        for c in c0..=c1 {
            out.push(r * 200 + c);
        }
    }
    out
}

fn hex_of(r: i32, c: i32) -> i32 {
    r * 200 + c
}

#[test]
fn one_person_that_cuts_moves_to_keep_ground_connected() {
    // Two walkable rooms joined by a single 1-hex-wide bridge at (100, 100).
    let mut hexes = room_hexes(97, 103, 94, 98);
    hexes.extend(room_hexes(97, 103, 102, 106));
    let bridge = hex_of(100, 100);
    // Connect left room col 98 -> (100, 99) -> bridge (100, 100) -> (100, 101) -> right room col 102.
    let approach_l = hex_of(100, 99);
    let approach_r = hex_of(100, 101);
    hexes.extend([approach_l, bridge, approach_r]);
    let (mut s, frame) = scene_with_walkable(&hexes);
    s.options.entrance_near = Some(hex_point(&frame, hex_of(100, 95)));
    scenes::add_door(&mut s, hex_of(100, 106), 0xb01, 0xd01, None);
    s.critters = vec![critter(
        0,
        "synthetic.esm:00c001",
        "BridgeWatcher",
        hex_point(&frame, bridge),
        0.0,
    )];

    let built = build_map(&s.input()).unwrap();
    assert_eq!(built.places_off_cuts.moved, 1, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.kept, 0, "{:?}", built.report.notes);
    let placed = built.report.critters[0].hex;
    assert_ne!(placed, bridge);
    let taken = BTreeSet::from([placed]);
    assert_eq!(connected_components(&built.walkable, &taken), 1);
    assert!(
        built
            .report
            .notes
            .iter()
            .any(|n| n.contains("kept walkable ground in one piece")),
        "{:?}",
        built.report.notes
    );
}

#[test]
fn one_person_that_does_not_cut_stays_put() {
    // Open room with a 1-hex dead-end alcove leaf at (96, 100).
    let mut hexes = room_hexes(97, 103, 96, 104);
    let leaf = hex_of(96, 100);
    hexes.push(leaf);
    let open = hex_of(100, 100);
    let (mut s, frame) = scene_with_walkable(&hexes);
    s.critters = vec![
        critter(
            0,
            "synthetic.esm:00c001",
            "OpenOne",
            hex_point(&frame, open),
            0.0,
        ),
        critter(
            0,
            "synthetic.esm:00c002",
            "AlcoveOne",
            hex_point(&frame, leaf),
            0.0,
        ),
    ];

    let built = build_map(&s.input()).unwrap();
    assert_eq!(built.places_off_cuts.moved, 0, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.kept, 0, "{:?}", built.report.notes);
    assert_eq!(built.report.critters[0].hex, open);
    assert_eq!(built.report.critters[0].steps, 0);
    assert_eq!(built.report.critters[1].hex, leaf);
    assert_eq!(built.report.critters[1].steps, 0);
    assert!(built.report.notes.is_empty(), "{:?}", built.report.notes);
}

#[test]
fn two_people_who_cut_together_leave_the_aisle_open() {
    // Two rooms joined by a 2-hex-wide corridor: rows 99 and 100 across col 99..=101.
    let mut hexes = room_hexes(96, 103, 94, 98);
    hexes.extend(room_hexes(96, 103, 102, 106));
    hexes.extend(room_hexes(99, 100, 99, 101));
    let first = hex_of(99, 100);
    let second = hex_of(100, 100);
    let left_need = hex_of(100, 95);
    let right_need = hex_of(100, 105);
    let (mut s, frame) = scene_with_walkable(&hexes);
    s.options.entrance_near = Some(hex_point(&frame, left_need));
    scenes::add_door(&mut s, hex_of(100, 106), 0xb01, 0xd01, None);
    let empty = BTreeSet::new();
    let needed = BTreeSet::from([left_need, right_need]);
    let walk_mask: Vec<bool> = {
        let mut m = vec![false; 40_000];
        for &h in &hexes {
            m[h as usize] = true;
        }
        m
    };
    assert!(!cuts_ground(&walk_mask, &empty, &needed, first));
    assert!(!cuts_ground(&walk_mask, &empty, &needed, second));
    assert!(cuts_ground(
        &walk_mask,
        &BTreeSet::from([first]),
        &needed,
        second
    ));

    s.critters = vec![
        critter(
            0,
            "synthetic.esm:00c001",
            "First",
            hex_point(&frame, first),
            0.0,
        ),
        critter(
            0,
            "synthetic.esm:00c002",
            "Second",
            hex_point(&frame, second),
            0.0,
        ),
    ];

    let built = build_map(&s.input()).unwrap();
    let again = build_map(&s.input()).unwrap();
    assert_eq!(built.report.critters, again.report.critters);
    assert_eq!(built.places_off_cuts, again.places_off_cuts);
    assert_eq!(built.places_off_cuts.moved, 1, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.kept, 0, "{:?}", built.report.notes);
    assert_eq!(built.report.critters[0].hex, first);
    assert_ne!(built.report.critters[1].hex, second);
    let taken: BTreeSet<i32> = built.report.critters.iter().map(|c| c.hex).collect();
    assert_eq!(connected_components(&built.walkable, &taken), 1);
}

#[test]
fn no_free_non_cutting_hex_keeps_place_and_reports_it() {
    // 1-hex-wide line in even column 100:
    //   h0 (98, 100): entrance (reserved)
    //   h1 (99, 100): ONLY free hex — cuts h0 from {h2, h3}
    //   h2 (100, 100): door return_hex (2 steps from door_hex, reserved)
    //   h3 (101, 100): door exit grid (1 step from door_hex, reserved)
    let h0 = hex_of(98, 100);
    let h1 = hex_of(99, 100);
    let h2 = hex_of(100, 100);
    let h3 = hex_of(101, 100);
    let door_hex = hex_of(102, 100);
    let (mut s, frame) = scene_with_walkable(&[h0, h1, h2, h3]);
    scenes::add_door(&mut s, door_hex, 0xb01, 0xd01, None);
    s.options.entrance_near = Some(hex_point(&frame, h0));
    s.critters = vec![critter(
        0,
        "synthetic.esm:00c001",
        "TrappedOnBridge",
        hex_point(&frame, h1),
        0.0,
    )];

    let built = build_map(&s.input()).unwrap();
    assert_eq!(built.report.entry_hex, h0, "entrance should take h0");
    assert_eq!(built.report.critters.len(), 1);
    assert_eq!(built.report.critters[0].hex, h1);
    assert_eq!(built.places_off_cuts.moved, 0, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.kept, 1, "{:?}", built.report.notes);
    assert!(
        built
            .report
            .notes
            .iter()
            .any(|n| n.contains("kept on hex") && n.contains("no free hex avoids it")),
        "{:?}",
        built.report.notes
    );
}

#[test]
fn a_nook_without_anything_needed_is_spared() {
    // Open room with a 2-hex corridor nook: (97, 100) -> mouth (96, 100) -> nook (95, 100).
    // Occupying mouth (96, 100) parts nook (95, 100) from the room, but the
    // nook holds nothing needed so the cut is spared and the person stays put.
    let mut hexes = room_hexes(98, 103, 96, 104);
    let neck = hex_of(97, 100);
    let mouth = hex_of(96, 100);
    let nook = hex_of(95, 100);
    hexes.extend([neck, mouth, nook]);
    let walk_mask: Vec<bool> = {
        let mut m = vec![false; 40_000];
        for &h in &hexes {
            m[h as usize] = true;
        }
        m
    };
    let entrance = hex_of(102, 100);
    let needed = BTreeSet::from([entrance]);
    assert_eq!(
        classify_ground_cut(&walk_mask, &BTreeSet::new(), &needed, mouth),
        CutVerdict::Spared
    );
    assert!(!cuts_ground(&walk_mask, &BTreeSet::new(), &needed, mouth));

    let (mut s, frame) = scene_with_walkable(&hexes);
    s.options.entrance_near = Some(hex_point(&frame, entrance));
    s.critters = vec![critter(
        0,
        "synthetic.esm:00c001",
        "NookGuard",
        hex_point(&frame, mouth),
        0.0,
    )];
    let built = build_map(&s.input()).unwrap();
    assert_eq!(built.report.critters[0].hex, mouth);
    assert_eq!(built.report.critters[0].steps, 0);
    assert_eq!(built.places_off_cuts.moved, 0, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.kept, 0, "{:?}", built.report.notes);
    assert_eq!(built.places_off_cuts.spared, 1, "{:?}", built.report.notes);
}

#[test]
fn an_arrival_stays_where_it_was_and_is_not_stepped_onto() {
    // Two rooms joined by a 1-hex bridge (100, 100). A player arrival marker
    // stands on (100, 99) right beside the bridge. The bridge watcher must
    // move off (100, 100) without stepping onto the arrival hex (100, 99).
    let mut hexes = room_hexes(97, 103, 94, 98);
    hexes.extend(room_hexes(97, 103, 102, 106));
    let approach_l = hex_of(100, 99);
    let bridge = hex_of(100, 100);
    let approach_r = hex_of(100, 101);
    hexes.extend([approach_l, bridge, approach_r]);
    let (mut s, frame) = scene_with_walkable(&hexes);
    s.options.entrance_near = Some(hex_point(&frame, hex_of(100, 95)));
    s.options.arrival_markers = BTreeSet::from([(0, approach_l)]);
    scenes::add_door(&mut s, hex_of(100, 106), 0xb01, 0xd01, None);
    s.critters = vec![critter(
        0,
        "synthetic.esm:00c001",
        "BridgeWatcher",
        hex_point(&frame, bridge),
        0.0,
    )];

    let built = build_map(&s.input()).unwrap();
    assert_eq!(built.report.entry_hex, hex_of(100, 95));
    let placed = built.report.critters[0].hex;
    assert_ne!(placed, bridge);
    assert_ne!(placed, approach_l, "critter must not step onto arrival");
    assert_eq!(built.places_off_cuts.moved, 1, "{:?}", built.report.notes);
}
