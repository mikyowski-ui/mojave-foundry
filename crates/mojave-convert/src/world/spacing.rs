//! Room between the world map's areas (`city_spacing` of the world file,
//! contracts 14.64).
//!
//! The engine heads for a city taken from the town list at a point up to 16
//! pixels a side off its centre and enters it only from inside its circle
//! (SPEC-019 3.12.3), so a Small circle is mostly missed
//! (`emit::city::arrival_share`). How large a circle can be is a matter of
//! its neighbours ([`super::project::area_sizes`]): this step moves areas
//! apart so that circles can be larger, at the price of their place on the
//! source's map. It runs after [`super::project::project`] and changes
//! nothing unless the world file asks for it.

use vault_formats::fallout2::city::AreaSize;

use super::config::CitySpacing;
use super::partition::Partition;
use super::project::{AREA_GAP_PX, Projection, area_sizes, bounds, place};

/// The rounds [`settle`] takes at most for each pixel of distance.
const ROUNDS: usize = 1000;

/// Two areas whose order on an axis stays: `first` at least a pixel
/// further along `axis` than `second`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Order {
    first: usize,
    second: usize,
    axis: usize,
}

/// One point of [`settle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spot {
    at: [i32; 2],
    /// The radius its circle is to have.
    radius: i32,
    /// A spot that does not move still pushes the others.
    moves: bool,
}

/// Moves `spots` apart until every two centres are far enough for both to
/// have the larger of their two radii (`area_sizes`: more than twice the
/// radius), or as far as [`ROUNDS`] get, and returns where they are. A pair
/// that is too close moves apart along the line between them, half the
/// missing distance each, or all of it when only one moves. The distance
/// asked for grows by a pixel at a time, so that a dense quarter swells as a
/// whole (asked for at once, areas jump over each other). `orders` are kept;
/// a spot that moves stays within `lo` and `hi`; one with room is not moved.
fn settle(spots: &[Spot], orders: &[Order], lo: [i32; 2], hi: [i32; 2]) -> Vec<[i32; 2]> {
    // Two pixels more than needed: rounding takes up to 1.42, and a round
    // that leaves less than half a pixel missing is the last.
    let wanted = |a: &Spot, b: &Spot| 2 * a.radius.max(b.radius) + 3;
    let last = spots.iter().map(|s| 2 * s.radius + 3).max().unwrap_or(0);
    let mut at: Vec<[f64; 2]> = spots.iter().map(|s| s.at.map(f64::from)).collect();
    // Moves `i` by `push` against `j`, shared by those of the two that move.
    let shift = |at: &mut Vec<[f64; 2]>, i: usize, j: usize, push: [f64; 2]| {
        let share = match (spots[i].moves, spots[j].moves) {
            (true, true) => [0.5, 0.5],
            (true, false) => [1.0, 0.0],
            (false, true) => [0.0, 1.0],
            (false, false) => [0.0, 0.0],
        };
        for axis in 0..2 {
            at[i][axis] += push[axis] * share[0];
            at[j][axis] -= push[axis] * share[1];
        }
    };
    for stage in 1..=last {
        for _ in 0..ROUNDS {
            let mut settled = true;
            for i in 0..spots.len() {
                for j in 0..i {
                    if !(spots[i].moves || spots[j].moves) {
                        continue;
                    }
                    let want = f64::from(wanted(&spots[i], &spots[j]).min(stage));
                    let mut d = [at[i][0] - at[j][0], at[i][1] - at[j][1]];
                    let mut length = (d[0] * d[0] + d[1] * d[1]).sqrt();
                    if length >= want {
                        continue;
                    }
                    let missing = want - length;
                    if length < 1e-6 {
                        // One spot: a direction of its own for each.
                        let angle = i as f64 * 2.4;
                        d = [angle.cos(), angle.sin()];
                        length = 1.0;
                    }
                    shift(&mut at, i, j, d.map(|v| v / length * missing));
                    settled &= missing < 0.5;
                }
            }
            for o in orders {
                let ahead = at[o.first][o.axis] - at[o.second][o.axis];
                if ahead < 1.0 {
                    let mut push = [0.0; 2];
                    push[o.axis] = 1.01 - ahead;
                    shift(&mut at, o.first, o.second, push);
                    settled = false;
                }
            }
            for (p, _) in at.iter_mut().zip(spots).filter(|(_, s)| s.moves) {
                for axis in 0..2 {
                    p[axis] = p[axis].clamp(f64::from(lo[axis]), f64::from(hi[axis]));
                }
            }
            if settled {
                break;
            }
        }
    }
    at.iter().map(|p| p.map(|v| v.round() as i32)).collect()
}

/// `Large`: every circle large, from the places the source gives (`wanted`).
/// The areas of the main worldspace's plane (`main`) are settled first and
/// do not move for the others.
fn all_large(wanted: &[[i32; 2]], main: &[bool], world: [i32; 2]) -> Vec<[i32; 2]> {
    let (lo, hi) = bounds(world);
    let mut out = wanted.to_vec();
    let mut taken: Vec<[i32; 2]> = Vec::new();
    for pass in [true, false] {
        let of: Vec<usize> = (0..wanted.len()).filter(|i| main[*i] == pass).collect();
        let spot = |at, moves| Spot {
            at,
            radius: AreaSize::Large.radius(),
            moves,
        };
        let spots: Vec<Spot> = taken
            .iter()
            .map(|at| spot(*at, false))
            .chain(of.iter().map(|i| spot(wanted[*i], true)))
            .collect();
        let settled = settle(&spots, &[], lo, hi);
        for (i, at) in of.iter().zip(settled.into_iter().skip(taken.len())) {
            // Where the world had no room: the nearest free pixel.
            out[*i] = place(at, &mut taken, world);
        }
    }
    out
}

/// `SmallToMedium`: only the areas whose circle is Small at `points` move,
/// as far as Medium needs. Every other area stays where it is, as large as
/// it is, and no area changes order with its nearest neighbour, north and
/// south or east and west.
fn small_to_medium(points: &[[i32; 2]], world: [i32; 2]) -> Vec<[i32; 2]> {
    let (lo, hi) = bounds(world);
    let sizes = area_sizes(points, world);
    let small = |i: usize| sizes[i] == AreaSize::Small;
    // Those that stay first, so that the others are placed around them.
    let (stay, go): (Vec<usize>, Vec<usize>) = (0..points.len()).partition(|i| !small(*i));
    let row: Vec<usize> = stay.iter().chain(&go).copied().collect();
    let spots: Vec<Spot> = row
        .iter()
        .map(|i| Spot {
            at: points[*i],
            radius: sizes[*i].radius().max(AreaSize::Medium.radius()),
            moves: small(*i),
        })
        .collect();
    let mut orders = Vec::new();
    for a in 0..spots.len() {
        let Some(b) = nearest(&spots, a) else {
            continue;
        };
        for axis in 0..2 {
            let (first, second) = match spots[a].at[axis].cmp(&spots[b].at[axis]) {
                std::cmp::Ordering::Greater => (a, b),
                std::cmp::Ordering::Less => (b, a),
                std::cmp::Ordering::Equal => continue,
            };
            let order = Order {
                first,
                second,
                axis,
            };
            if (spots[a].moves || spots[b].moves) && !orders.contains(&order) {
                orders.push(order);
            }
        }
    }
    let settled = settle(&spots, &orders, lo, hi);
    let mut out = points.to_vec();
    let mut taken: Vec<[i32; 2]> = stay.iter().map(|i| points[*i]).collect();
    for (i, at) in row.iter().zip(settled).skip(stay.len()) {
        out[*i] = place(at, &mut taken, world);
    }
    out
}

/// The spot nearest to `spots[a]`, the first of equal ones.
fn nearest(spots: &[Spot], a: usize) -> Option<usize> {
    let distance = |b: usize| -> i64 {
        (0..2)
            .map(|k| i64::from(spots[a].at[k] - spots[b].at[k]).pow(2))
            .sum()
    };
    (0..spots.len())
        .filter(|b| *b != a)
        .min_by_key(|b| distance(*b))
}

/// Where the areas are with `spacing`: from `today`, their pixels without
/// it, and `wanted`, the source's. Where the world has no room even for
/// Small circles clear of each other, today's pixels.
fn apart(
    spacing: CitySpacing,
    today: &[[i32; 2]],
    wanted: &[[i32; 2]],
    main: &[bool],
    world: [i32; 2],
) -> Vec<[i32; 2]> {
    let out = match spacing {
        CitySpacing::Off => return today.to_vec(),
        CitySpacing::SmallToMedium => small_to_medium(today, world),
        CitySpacing::Large => all_large(wanted, main, world),
    };
    let touch = |a: [i32; 2], b: [i32; 2]| {
        let d = i64::from(a[0] - b[0]).pow(2) + i64::from(a[1] - b[1]).pow(2);
        d < i64::from(AREA_GAP_PX).pow(2)
    };
    let crowded = (0..out.len()).any(|i| out[..i].iter().any(|b| touch(out[i], *b)));
    if crowded { today.to_vec() } else { out }
}

/// Moves the areas of a projected partition apart as `spacing` asks
/// (module notes); `Off` changes nothing.
pub fn space(p: &mut Partition, report: &mut Projection, world: [i32; 2], spacing: CitySpacing) {
    if spacing == CitySpacing::Off {
        return;
    }
    let today: Vec<[i32; 2]> = p.areas.iter().map(|a| a.map_xy).collect();
    let main: Vec<bool> = p.areas.iter().map(|a| a.world_xy.is_some()).collect();
    let apart = apart(spacing, &today, &report.wanted, &main, world);
    let off = today.iter().zip(&apart).filter(|(a, b)| a != b).count();
    report.spacing = Some(format!(
        "{}: {off} of {} areas moved for larger circles",
        spacing.name(),
        p.areas.len()
    ));
    report.moved.clear();
    for ((area, at), wanted) in p.areas.iter_mut().zip(apart).zip(&report.wanted) {
        area.map_xy = at;
        let d = [at[0] - wanted[0], at[1] - wanted[1]];
        area.moved_px = ((d[0].pow(2) + d[1].pow(2)) as f32).sqrt();
        if area.moved_px > 0.0 {
            report.moved.push((area.name.clone(), area.moved_px));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORLD: [i32; 2] = [1400, 1500];

    /// A lone area; a crowded quarter of 25; four areas in a row, the outer
    /// ones Medium and Large beside Small ones; a pair in the corner of the
    /// bounds; two a pixel apart on one axis, one of which a third pushes
    /// past the other when nothing keeps their order.
    fn town() -> Vec<[i32; 2]> {
        let mut points = vec![[300, 300]];
        for y in 0..5 {
            for x in 0..5 {
                points.push([900 + x * 17 + y, 900 + y * 17 - 2 * x]);
            }
        }
        points.extend([[500, 600], [530, 600], [560, 604], [577, 601], [618, 601]]);
        points.extend([[1370, 700], [1360, 713]]);
        points.extend([[300, 900], [301, 916], [283, 900]]);
        points
    }

    /// No two circles touch: the centres are further apart than both radii.
    fn clear_of_each_other(points: &[[i32; 2]]) {
        let sizes = area_sizes(points, WORLD);
        for (i, a) in points.iter().enumerate() {
            for (j, b) in points[..i].iter().enumerate() {
                let d = f64::from(a[0] - b[0]).hypot(f64::from(a[1] - b[1]));
                let radii = sizes[i].radius() + sizes[j].radius();
                assert!(d > f64::from(radii), "{a:?} {b:?}: {d} {radii}");
            }
        }
    }

    #[test]
    fn small_areas_get_a_medium_circle_and_nothing_else_moves() {
        let points = town();
        let before = area_sizes(&points, WORLD);
        for size in [AreaSize::Small, AreaSize::Medium, AreaSize::Large] {
            assert!(before.contains(&size), "{size:?}");
        }
        let apart = small_to_medium(&points, WORLD);
        let after = area_sizes(&apart, WORLD);
        for i in 0..points.len() {
            if before[i] == AreaSize::Small {
                assert!(after[i].radius() >= AreaSize::Medium.radius(), "{i}");
            } else {
                assert_eq!(apart[i], points[i], "an area with room stays");
                assert_eq!(after[i], before[i], "and keeps its circle");
            }
        }
        clear_of_each_other(&apart);
        let (lo, hi) = bounds(WORLD);
        assert!(
            apart
                .iter()
                .all(|a| (0..2).all(|k| (lo[k]..=hi[k]).contains(&a[k])))
        );
        // Every area and its nearest neighbour stand as they stood.
        let spots: Vec<Spot> = points
            .iter()
            .map(|at| Spot {
                at: *at,
                radius: 0,
                moves: true,
            })
            .collect();
        for a in 0..points.len() {
            let b = nearest(&spots, a).unwrap();
            for k in 0..2 {
                let (was, is) = (points[a][k] - points[b][k], apart[a][k] - apart[b][k]);
                assert!(
                    was == 0 || was.signum() == is.signum(),
                    "{a} {b}: {was} {is}"
                );
            }
        }
        // With room for all nothing moves.
        let roomy = [[300, 300], [400, 300], [300, 330]];
        assert_eq!(small_to_medium(&roomy, WORLD), roomy);
    }

    #[test]
    fn all_large_gives_every_area_a_large_circle() {
        let mut points = town();
        // Two on one pixel, as the source can have them.
        points.push([900, 900]);
        let mut main = vec![true; points.len()];
        main[3] = false;
        let apart = all_large(&points, &main, WORLD);
        assert!(
            area_sizes(&apart, WORLD)
                .iter()
                .all(|s| *s == AreaSize::Large)
        );
        clear_of_each_other(&apart);
        assert_eq!(apart[0], points[0], "an area with room stays");
        // The main plane does not move for the others.
        let of_main = |points: &[[i32; 2]]| -> Vec<[i32; 2]> {
            points
                .iter()
                .zip(&main)
                .filter_map(|(p, m)| m.then_some(*p))
                .collect()
        };
        let alone = of_main(&points);
        assert_eq!(
            of_main(&apart),
            all_large(&alone, &vec![true; alone.len()], WORLD)
        );
    }

    #[test]
    fn a_world_with_no_room_stays_as_it_is() {
        // 12 by 12 areas 16 pixels apart, and room for hardly more.
        let world = [250, 250];
        let today: Vec<[i32; 2]> = (0..144)
            .map(|i| [34 + i % 12 * 16, 34 + i / 12 * 16])
            .collect();
        for spacing in [CitySpacing::SmallToMedium, CitySpacing::Large] {
            let out = apart(spacing, &today, &today, &[true; 144], world);
            assert_eq!(out, today, "{spacing:?}");
        }
        // Off is today's place, whatever the source wanted.
        let out = apart(
            CitySpacing::Off,
            &today,
            &[[0, 0]; 144],
            &[true; 144],
            world,
        );
        assert_eq!(out, today);
    }
}
