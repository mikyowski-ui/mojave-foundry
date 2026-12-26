//! Trigger boxes that reach into a window though their centre lies in none
//! (contracts 14.108): the map each counts on, with the part that is there.

use std::collections::{BTreeMap, BTreeSet};

use map_builder::walk::Frame;

use super::edge::View;
use crate::placements::{TriggerSpot, reaching_box};

/// One of them, for the map it counts on.
#[derive(Debug, Clone)]
pub(super) struct Reaching {
    /// Its part on the map; the elevation is still to be found.
    pub spot: TriggerSpot,
    /// The reference, moved to the middle of that part.
    pub reference: mir::Reference,
}

/// The boxes whose centre lies in no window of their worldspace, by map:
/// each on the one map it covers the most hexes of (ties to the first), so
/// that nobody sets it off twice.
pub(super) fn reaching(maps: &[(View<'_>, Frame)]) -> Vec<Vec<Reaching>> {
    let volumes = |map: &View<'_>| {
        let all = map.cells.iter().flat_map(|cell| &cell.references);
        all.filter(|r| r.trigger_volume && !r.flags.deleted && r.transform.is_finite())
            .cloned()
            .collect::<Vec<_>>()
    };
    let outside = |map: &View<'_>, r: &mir::Reference| {
        let [x, y, _] = r.transform.position;
        super::distance_to_window(&map.window, x, y) > 0.0
    };
    // Inside a window it is that map's own.
    let held: BTreeSet<String> = maps
        .iter()
        .flat_map(|(map, _)| {
            volumes(map)
                .into_iter()
                .filter(|r| !outside(map, r))
                .map(|r| r.form.to_string())
        })
        .collect();
    let mut best: BTreeMap<String, (usize, usize, Reaching)> = BTreeMap::new();
    for (m, (map, frame)) in maps.iter().enumerate().filter(|(_, (map, _))| map.takes) {
        for mut reference in volumes(map) {
            let key = reference.form.to_string();
            if held.contains(&key) {
                continue;
            }
            let people = map.cells.iter().flat_map(|cell| &cell.references);
            let Some((spot, covered)) = reaching_box(frame, &reference, people) else {
                continue;
            };
            if best.get(&key).is_some_and(|(n, ..)| *n >= covered) {
                continue;
            }
            let Some(at) = frame.hex_centre_tile(spot.hex) else {
                continue;
            };
            let [x, y] = frame.source_of_tile(at);
            reference.transform.position[0] = x as f32;
            reference.transform.position[1] = y as f32;
            best.insert(key, (covered, m, Reaching { spot, reference }));
        }
    }
    let mut out = vec![Vec::new(); maps.len()];
    for (_, m, one) in best.into_values() {
        out[m].push(one);
    }
    out
}
