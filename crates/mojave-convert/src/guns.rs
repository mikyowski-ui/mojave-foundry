//! Where the shot of a gun ends that a script fires (`X.FireWeapon W`,
//! contracts 14.184): along the way the gun points in the source, as far as
//! the weapon carries, up to the first wall.

use std::collections::BTreeSet;

use map_builder::walk::Frame;

/// So many hexes one behind the other with no ground are a wall; fewer are a
/// table or a crate, and the shot goes over it.
const WALL: usize = 4;
/// A gun that points up or down by more than this, in thousandths of a
/// radian, hits nobody on its floor (45 degrees).
const STEEP: i32 = 785;

/// A gun this much above what sets it off, or as much below, in game units,
/// shoots on that thing's floor: a person's height.
const HIGH: i32 = 128;

/// Where a gun's shot starts, by the thing that sets it off: that one stands
/// on `hex`, and the gun is `off` from it in the source (east, north, up).
/// None when they are on two floors.
///
/// Hexes are coarse: each thing goes to the middle of its own, and a gun two
/// steps from a plate, from the middle of its hex, can miss the plate it is
/// aimed at.
pub fn start(frame: &Frame, hex: u32, off: [i32; 3], turn: f64) -> Option<[f64; 2]> {
    if off[2].abs() > HIGH {
        return None;
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    let [x, y] = [off[0], off[1]].map(f64::from);
    let by = frame.source_of_tile(frame.hex_centre_tile(i32::try_from(hex).ok()?)?);
    Some([by[0] + x * cos + y * sin, by[1] - x * sin + y * cos])
}

/// The hexes of a shot from `start`, each beside the one before. `facing` is
/// the gun's turn about the vertical and up or down (`rz`, `rx`), in
/// thousandths of a radian; `turn` the map's own, in degrees; `range` in
/// hexes; `ground` the hexes to walk on.
/// None for a gun that points at the sky, or at nothing but a wall.
pub fn way(
    frame: &Frame,
    start: [f64; 2],
    facing: [i32; 2],
    turn: f64,
    range: u32,
    ground: &BTreeSet<u32>,
) -> Option<Vec<u32>> {
    let [about, up] = facing.map(|v| f64::from(v) / 1000.0);
    let up = up.sin().asin();
    if (up * 1000.0).abs() > f64::from(STEEP) {
        return None;
    }
    let yaw = about + turn.to_radians();
    let (east, north) = yaw.sin_cos();
    let step = frame.tile_units() / 16.0;
    let first = frame.hex_of_source(start[0], start[1]);
    let mut line = vec![u32::try_from(first?).ok()?];
    let mut far = 0.0;
    while line.len() <= range as usize {
        far += step;
        let next = frame.hex_of_source(start[0] + east * far, start[1] + north * far);
        let Some(next) = next.and_then(|h| u32::try_from(h).ok()) else {
            break;
        };
        if line.last() == Some(&next) {
            continue;
        }
        // Between two rows the hexes' edges interlock: out into the other
        // row and back again is no way.
        if line.len() > 1 && line[line.len() - 2] == next {
            line.pop();
        } else {
            line.push(next);
        }
    }
    let first = line.iter().position(|h| ground.contains(h))?;
    let mut last = first;
    let mut blocked = 0;
    for (i, h) in line.iter().enumerate().skip(first) {
        if ground.contains(h) {
            (last, blocked) = (i, 0);
        } else {
            blocked += 1;
            if blocked == WALL {
                break;
            }
        }
    }
    line.truncate(last + 1);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hexes of a line of `n` steps in direction `side`.
    fn row(from: i32, side: u8, n: i32) -> Vec<u32> {
        let step = |k| vault_formats::geometry::HexGrid::step(from, side, k).ok();
        (0..=n).filter_map(step).map(|h| h as u32).collect()
    }

    #[test]
    fn a_shot_ends_at_its_range_or_at_a_wall() {
        let frame = crate::treads::frame().expect("a frame");
        for side in 0..6u8 {
            let yaw = frame.yaw_of_orientation(side).expect("a yaw");
            let facing = [(f64::from(yaw) * 1000.0).round() as i32, 0];
            let way = row(20100, side, 30);
            let ground: BTreeSet<u32> = way.iter().copied().collect();
            let middle = start(&frame, 20100, [0; 3], 0.0).expect("a start");
            let end = |facing, turn, ground: &_| {
                let hexes = super::way(&frame, middle, facing, turn, 10, ground)?;
                assert!(hexes.iter().eq(way.iter().take(hexes.len())), "{hexes:?}");
                hexes.last().copied()
            };
            assert_eq!(end(facing, 0.0, &ground), Some(way[10]), "side {side}");
            // The map turned one way and the gun the other: the same line.
            let turned = [facing[0] - 1571, 0];
            assert_eq!(end(turned, 90.0, &ground), Some(way[10]), "side {side}");
            // A crate is no wall; four hexes are.
            let without = |gone: std::ops::Range<usize>| -> BTreeSet<u32> {
                let gone = &way[gone];
                ground
                    .iter()
                    .copied()
                    .filter(|h| !gone.contains(h))
                    .collect()
            };
            assert_eq!(end(facing, 0.0, &without(4..7)), Some(way[10]));
            assert_eq!(end(facing, 0.0, &without(4..8)), Some(way[3]));
            // The gun itself stands in one.
            assert_eq!(end(facing, 0.0, &without(0..5)), Some(way[10]));
            // Up, and nowhere.
            assert_eq!(end([facing[0], 1571], 0.0, &ground), None);
            assert_eq!(end(facing, 0.0, &BTreeSet::new()), None);
        }
    }

    /// However a gun and what sets it off lie between the hexes, the shot
    /// goes over that thing when it is aimed there, step by step.
    #[test]
    fn a_shot_goes_over_what_sets_the_gun_off() {
        let frame = crate::treads::frame().expect("a frame");
        let ground: BTreeSet<u32> = (0..40_000).collect();
        const PLATE: u32 = 20_100;
        for about in (0..6283).step_by(97) {
            for far in [150.0, 230.0, 420.0] {
                let yaw = f64::from(about) / 1000.0;
                let off = [-yaw.sin() * far, -yaw.cos() * far].map(|v| v.round() as i32);
                let off = [off[0], off[1], 80];
                for turn in [0.0, 90.0] {
                    let from = start(&frame, PLATE, off, turn).expect("a start");
                    let hexes = way(&frame, from, [about, 0], turn, 10, &ground).expect("a way");
                    assert!(hexes.contains(&PLATE), "{about} {far} {turn}: {hexes:?}");
                    for pair in hexes.windows(2) {
                        let [a, b] = [pair[0], pair[1]].map(|h| h as i32);
                        let apart = vault_formats::HexGrid::lattice_distance(a, b);
                        assert_eq!(apart.ok(), Some(1), "{hexes:?}");
                    }
                }
            }
        }
        // On another floor it has nothing to say.
        assert_eq!(start(&frame, PLATE, [0, 100, 210], 0.0), None);
    }
}
