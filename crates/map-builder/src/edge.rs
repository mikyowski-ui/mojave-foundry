//! People who stand just beyond a map's window (contracts 14.96).
//!
//! An exterior is cut into square windows, and somebody a few steps past
//! the edge of the nearest one stood on no map at all. The converter names
//! them ([`EdgePerson`], [`crate::BuildOptions::edge_people`]) with their
//! position drawn in to the edge; here each gets the free hex nearest that
//! point, last of all, so that nobody else moves for them:
//!
//! - on ground the player reaches from where he comes in, at most [`REACH`]
//!   steps from the point;
//! - at least [`EXIT_GAP`] steps from every exit grid;
//! - not within [`LANDING`] steps of a place the player arrives at, unless
//!   the source has him as near to it: no fight at an arrival the source
//!   does not have;
//! - at most [`LIMIT`] to a map, in the order they are given.
//!
//! A dead one counts for no limit and may lie near an exit or an arrival.
//! Who finds no such hex is left out, with the reason in the report.

use std::collections::BTreeSet;

use crate::SkippedCritter;
use crate::critters;
use crate::plan::MapPlan;

/// How many of them a map takes, the dead not counted.
pub const LIMIT: usize = 6;
/// The most steps between the point on the edge and the hex.
pub const REACH: i32 = 6;
/// The fewest steps to an exit grid.
pub const EXIT_GAP: i32 = 3;
/// The fewest steps to a place the player arrives at.
pub const LANDING: i32 = 20;

/// Somebody beyond the window who is to stand at its edge. The placement
/// itself is among the map's critters, its position drawn in to the edge.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePerson {
    /// The reference's form key.
    pub reference: String,
    /// Where the source has him.
    pub at: [f32; 2],
}

/// The hexes of `ground` (walkable, off the map's border) one of them may
/// take: see the module notes. `far` says how many steps the source has him
/// from a hex.
fn allowed(
    ground: &[bool],
    reserved: &BTreeSet<i32>,
    exits: &BTreeSet<i32>,
    landings: &BTreeSet<i32>,
    dead: bool,
    far: impl Fn(i32) -> f64,
) -> Vec<bool> {
    let mut allowed = ground.to_vec();
    for hex in reserved {
        if let Some(free) = allowed.get_mut(*hex as usize) {
            *free = false;
        }
    }
    if dead {
        return allowed;
    }
    let mut keep_off = |hex: i32, steps: i32| {
        for near in crate::exits::hexes_around(hex, steps - 1, false) {
            allowed[near as usize] = false;
        }
    };
    for exit in exits {
        keep_off(*exit, EXIT_GAP);
    }
    for landing in landings {
        if far(*landing) >= f64::from(LANDING) {
            keep_off(*landing, LANDING);
        }
    }
    allowed
}

/// Places the map's edge people, after everybody else.
pub(crate) fn place(plan: &mut MapPlan) {
    let people = plan.input.options.edge_people.clone();
    let mut living = 0;
    for person in &people {
        let Some(index) = plan
            .input
            .critters
            .iter()
            .position(|c| c.reference == person.reference)
        else {
            continue;
        };
        let e = plan.critter_elevation[index];
        let dead = plan.input.critters[index].dead;
        let (spot_res, cut_counts, cut_notes) = if !dead && living == LIMIT {
            (
                Err(format!("the map's edge has its {LIMIT} people")),
                crate::PlaceCutCounts::default(),
                Vec::new(),
            )
        } else {
            stand(plan, e, index, person)
        };
        let elevation = &mut plan.elevations[e];
        elevation.places_off_cuts.add(cut_counts);
        for note in cut_notes {
            plan.notes.push(format!("elevation {e}: {note}"));
        }
        match spot_res {
            Ok(spot) => {
                living += usize::from(!dead);
                if plan.input.critters[index].hidden {
                    elevation.hidden_spots.push(spot);
                } else {
                    elevation.spots.push(spot);
                }
            }
            Err(why) => elevation.skipped_critters.push(SkippedCritter {
                reference: person.reference.clone(),
                index,
                reason: format!("beyond the edge: {why}"),
            }),
        }
    }
}

/// The spot of one of them on elevation `e`, or why there is none.
fn stand(
    plan: &MapPlan,
    e: usize,
    index: usize,
    person: &EdgePerson,
) -> (
    Result<critters::Spot, String>,
    crate::PlaceCutCounts,
    Vec<String>,
) {
    let elevation = &plan.elevations[e];
    let exits = elevation.grid_hexes();
    let mut landings = elevation.arrival_hexes();
    if e == plan.entrance_elevation {
        landings.extend(plan.entrance_hex());
    }
    let parts = crate::islands::components(|hex| elevation.walkable[hex as usize]);
    let reached: BTreeSet<usize> = landings.iter().filter_map(|h| parts.around(*h)).collect();
    let ground: Vec<bool> = (0_i32..)
        .zip(&elevation.walkable)
        .map(|(hex, walks)| {
            *walks
                && !crate::islands::on_border(hex)
                && parts.of(hex).is_some_and(|p| reached.contains(&p))
        })
        .collect();
    let mut reserved = crate::plan::critter_reserved(plan, e);
    let standing = elevation.spots.iter().chain(&elevation.hidden_spots);
    let living_standing: BTreeSet<i32> = elevation
        .spots
        .iter()
        .chain(&elevation.hidden_spots)
        .filter(|s| !plan.input.critters[s.index].dead)
        .map(|s| s.hex)
        .collect();
    reserved.extend(standing.map(|s| s.hex));
    let frame = &plan.frame;
    let centre = |hex: i32| Some(frame.source_of_tile(frame.hex_centre_tile(hex)?));
    let away = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    // The source units of one step along a row, off the middle of the map.
    let step = match (centre(20_100), centre(20_102)) {
        (Some(a), Some(b)) => away(a, b) / 2.0,
        _ => {
            return (
                Err("the map has no middle".to_owned()),
                crate::PlaceCutCounts::default(),
                Vec::new(),
            );
        }
    };
    let at = person.at.map(f64::from);
    let far = |hex: i32| centre(hex).map_or(f64::INFINITY, |c| away(c, at) / step);
    let allowed = allowed(
        &ground,
        &reserved,
        &exits,
        &landings,
        plan.input.critters[index].dead,
        far,
    );
    let floor_needed = crate::plan::elevation_needed_hexes(plan, e);
    let elevation = &plan.elevations[e];
    let (spots, skipped, cut_counts, cut_notes) = critters::place_with_occupied(
        frame,
        std::slice::from_ref(&plan.input.critters[index]),
        &allowed,
        &elevation.walkable,
        &BTreeSet::new(),
        &living_standing,
        &floor_needed,
        |_| Ok(REACH),
        false,
        &BTreeSet::new(),
    );
    let res = match (spots.into_iter().next(), skipped.into_iter().next()) {
        // The placement looks further in from a hex on the map's border.
        (Some(spot), _) if spot.steps <= REACH => Ok(critters::Spot { index, ..spot }),
        (_, Some(skip)) => Err(skip.reason),
        _ => Err(format!(
            "no free ground the player reaches within {REACH} steps"
        )),
    };
    (res, cut_counts, cut_notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::HexGrid;

    fn steps(a: i32, b: i32) -> i32 {
        HexGrid::lattice_distance(a, b).unwrap()
    }

    #[test]
    fn the_living_keep_off_exits_and_landings_and_the_dead_do_not() {
        let ground = vec![true; 40_000];
        let (exit, landing, taken) = (50 * 200 + 50, 100 * 200 + 100, 150 * 200 + 150);
        let one = |hex: i32| BTreeSet::from([hex]);
        let hexes = |dead: bool, far: f64| {
            let (r, e, l) = (one(taken), one(exit), one(landing));
            let mask = allowed(&ground, &r, &e, &l, dead, |_| far);
            move |hex: i32| mask[hex as usize]
        };
        let living = hexes(false, 60.0);
        assert!(!living(taken));
        for hex in 0..40_000 {
            if hex != taken {
                let free = steps(hex, exit) >= EXIT_GAP && steps(hex, landing) >= LANDING;
                assert_eq!(living(hex), free, "{hex}");
            }
        }
        // The source itself has him by the landing: only the exits count.
        let near = hexes(false, 12.0);
        assert!(near(landing + 1) && !near(exit + 1));
        let dead = hexes(true, 60.0);
        assert!(dead(landing + 1) && dead(exit + 1) && !dead(taken));
    }
}
