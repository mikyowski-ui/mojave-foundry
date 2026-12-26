//! Nobody is sent to stand on an exit (contracts 14.177): the testkit's town
//! with the goal of one of its people made an exit hex. The goal moves
//! beside it, whatever else asks for that place finds it where it was, and
//! without exits nothing changes.

use transpile::diag::Category;
use transpile::ir::{Anchor, HexAt, Module, Place, PlacedKind, SimConfig, SimSlice};
use transpile::testkit;

fn build(slice: &SimSlice) -> Module {
    let dir = tempfile::tempdir().unwrap();
    let mir = testkit::extract(dir.path(), false);
    transpile::build(&mir, slice, &SimConfig::default()).unwrap()
}

/// Every place a package of the town sends somebody to, in order.
fn places(module: &Module) -> Vec<Place> {
    module
        .runs
        .values()
        .flat_map(|run| run.slots.iter())
        .flat_map(|slot| slot.all_places().cloned())
        .collect()
}

/// Where a place's anchor is, when it never moves.
fn at(slice: &SimSlice, place: &Place) -> Option<HexAt> {
    match &place.anchor {
        Anchor::Hex(at) => Some(*at),
        Anchor::Ref(r) => slice
            .placement
            .objects
            .iter()
            .find(|o| o.reference.as_ref() == Some(r) && o.map == place.map)
            .filter(|o| o.kind != PlacedKind::Critter)
            .map(|o| HexAt {
                elevation: o.elevation,
                hex: o.hex,
            }),
        _ => None,
    }
}

#[test]
fn a_goal_on_an_exit_moves_beside_it_and_nothing_else_does() {
    let mut slice = testkit::slice(false);
    let before = build(&slice);
    let old = places(&before);
    let (map, exit) = old
        .iter()
        .find_map(|p| Some((p.map.clone(), at(&slice, p)?)))
        .expect("a package with a fixed place");
    // The ground runs up to the exit, as at a door.
    let mask = slice.walkable.get_mut(&map).unwrap();
    let mask = mask
        .iter_mut()
        .find(|m| m.elevation == exit.elevation)
        .unwrap();
    if !mask.hexes.contains(&exit.hex) {
        mask.hexes.push(exit.hex);
        mask.hexes.sort_unstable();
    }
    let without = places(&build(&slice));
    slice.exit_hexes = [(map.clone(), vec![exit])].into();
    let after = build(&slice);
    let new = places(&after);
    assert_eq!(without.len(), new.len());
    let mut moved = 0;
    for (was, is) in without.iter().zip(&new) {
        if was.map == map && at(&slice, was) == Some(exit) {
            let to = at(&slice, is).unwrap();
            assert_ne!(to, exit);
            assert_eq!(to.elevation, exit.elevation);
            assert!(slice.walkable[&map][0].hexes.contains(&to.hex));
            assert_eq!((was.radius, &was.exit_to), (is.radius, &is.exit_to));
            moved += 1;
        } else if !was.candidates.contains(&exit) && !was.patrol.contains(&exit) {
            assert_eq!(was, is);
        }
        assert!(!is.candidates.contains(&exit) && !is.patrol.contains(&exit));
    }
    assert!(moved > 0);
    let told = |m: &Module| {
        m.diagnostics
            .iter()
            .filter(|d| d.category == Category::ExitPlace)
            .count()
    };
    // The guard's door is told in both (contracts 14.180).
    assert_eq!(told(&before), 1);
    assert!(told(&after) > told(&before));
}
