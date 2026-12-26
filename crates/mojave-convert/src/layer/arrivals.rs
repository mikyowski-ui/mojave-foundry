//! Who comes in by a link whose arrival was moved further into the map
//! passes, in the source, the trigger volumes at the arrival's own place and
//! on the way from there (contracts 14.109): which volumes count that
//! arrival.

use std::collections::{BTreeSet, VecDeque};

use map_builder::walk::neighbours;
use vault_formats::HexGrid;

use crate::placements::{TriggerSpot, trigger_bounds};

/// An arrival at most this many hexes from the source's is not "moved": who
/// comes in walks through what lies between.
const MOVED: i32 = 3;
/// How far from the source's arrival hex, in hexes, the ground may begin
/// that a way starts on.
const GROUND: i32 = 6;
/// Somebody's height, in source units.
const HEIGHT: f32 = 128.0;
/// What a step up or down is, in source units: a volume that far over the
/// head or under the feet still counts.
const STEP: f32 = 64.0;

/// Where a link of another map, or of this one, sets the player down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Landing {
    pub elevation: u8,
    /// Our arrival hex.
    pub hex: i32,
    /// The hex under the source's arrival point, and that point.
    pub source: i32,
    pub at: [f32; 3],
}

/// Hexes by steps from `from` over `open` ground, without those `shut` says.
fn steps(open: &[bool], from: i32, to: i32, shut: impl Fn(i32) -> bool) -> Option<u32> {
    let walkable = |hex: i32| open.get(hex as usize).copied().unwrap_or(false);
    let mut seen = BTreeSet::from([from]);
    let mut queue = VecDeque::from([(from, 0)]);
    while let Some((hex, n)) = queue.pop_front() {
        if hex == to {
            return Some(n);
        }
        for next in neighbours(hex) {
            if walkable(next) && !shut(next) && seen.insert(next) {
                queue.push_back((next, n + 1));
            }
        }
    }
    None
}

/// How far the volume `reference` is above the head or below the feet of
/// somebody at height `z`, 0 when it reaches him.
fn height_gap(reference: &mir::Reference, z: f32) -> f32 {
    let half = trigger_bounds(reference).map_or(0.0, |b| {
        let half = if b.shape == "sphere" {
            b.half[0]
        } else {
            b.half[2]
        };
        (half * reference.transform.scale).abs()
    });
    let middle = reference.transform.position[2];
    (middle - half - (z + HEIGHT))
        .max(z - (middle + half))
        .max(0.0)
}

/// Whether who comes in at `landing` has passed the volume `spot` in the
/// source before he stands where the map sets him down: it holds the
/// source's arrival, or the walkable way from there leads through it (the
/// way round it, if there is one, is half as long again), at his height.
pub(super) fn passed(
    walkable: &[bool],
    landing: &Landing,
    spot: &TriggerSpot,
    reference: &mir::Reference,
) -> bool {
    let far = |a: i32, b: i32| HexGrid::lattice_distance(a, b).unwrap_or(i32::MAX);
    let covers = |hex: i32| spot.covers(hex);
    if spot.elevation != landing.elevation
        || far(landing.source, landing.hex) <= MOVED
        || covers(landing.hex)
    {
        return false;
    }
    let gap = height_gap(reference, landing.at[2]);
    if covers(landing.source) {
        return gap <= STEP;
    }
    // The ground may rise or fall by half of the way between.
    let [x, y, _] = reference.transform.position;
    let between = (x - landing.at[0]).hypot(y - landing.at[1]);
    if gap > STEP + between / 2.0 {
        return false;
    }
    let ground = |hex: &i32| walkable.get(*hex as usize).copied().unwrap_or(false);
    let Some(from) = (0..40_000)
        .filter(ground)
        .map(|hex| (far(landing.source, hex), hex))
        .filter(|(away, _)| *away <= GROUND)
        .min()
        .map(|(_, hex)| hex)
    else {
        return false;
    };
    if covers(from) {
        return true;
    }
    let Some(through) = steps(walkable, from, landing.hex, |_| false) else {
        return false;
    };
    steps(walkable, from, landing.hex, covers).is_none_or(|round| round * 2 >= through * 3)
}
