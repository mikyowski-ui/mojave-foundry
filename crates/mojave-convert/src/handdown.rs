//! Usable objects the interior height cut would drop (contracts 14.32).
//!
//! Each storey of an interior is sliced on its own, in one band of height
//! over one floor. A storey is not that flat: a landing, a pit or a merged
//! island belongs to it and lies above the cut or under the floor band, and
//! what stands there was left off every elevation. These are the pure parts
//! of the rule that hands such an object to one elevation: the floor it
//! belongs to ([`home`], [`home_in_sight`]) and the hex it stands on
//! ([`stand`]).

use std::collections::BTreeSet;

use map_builder::walk;

/// The height of the eyes over the floor, and how far they reach: the
/// source engine's activation ray starts at the eyes and is 150 units long.
pub(crate) const EYES: f32 = 120.0;
pub(crate) const REACH: f32 = 150.0;
/// How far past the navmesh a person really stands: the navmesh keeps off
/// the walls, tables and counters by about an actor's radius and more.
pub(crate) const INSET: f32 = 64.0;
/// How far beside the navmesh a person still goes for an object he sees
/// ([`home_in_sight`]): twice his reach, over a ledge or some rubble.
pub(crate) const ASIDE: f32 = 2.0 * REACH;
/// How far up he climbs to it, and how far down he lets himself.
const CLIMB: f32 = EYES;
const DROP: f32 = 2.0 * EYES;

/// A walked triangle of the interior's navmesh and the elevation built from
/// it; `None`: its storey is not built.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Surface {
    pub corners: [[f32; 3]; 3],
    pub elevation: Option<usize>,
}

/// Where an object belongs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Home {
    /// On this elevation, over a floor at this source height.
    On { elevation: usize, floor_z: f32 },
    /// On a floor of a storey that is not built.
    NotBuilt { floor_z: f32 },
    /// Nobody standing on any walked floor reaches it: a merchant's chest
    /// under the floor, a level without navmesh, a speaker under a roof.
    OutOfReach,
}

/// The plan distance from `p` to a triangle, and the triangle's height at
/// its point nearest `p`.
fn nearest_point(t: &[[f32; 3]; 3], p: [f32; 2]) -> (f32, f32) {
    let (off, at) = nearest_spot(t, p);
    (off, at[2])
}

/// The plan distance from `p` to a triangle, and the triangle's point
/// nearest `p`.
fn nearest_spot(t: &[[f32; 3]; 3], p: [f32; 2]) -> (f32, [f32; 3]) {
    let [a, b, c] = t;
    let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if det.abs() > 1.0e-3 {
        let u = ((p[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (p[1] - a[1])) / det;
        let v = ((b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1])) / det;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
            let z = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
            return (0.0, [p[0], p[1], z]);
        }
    }
    let mut best = (f32::INFINITY, *a);
    for (s, e) in [(a, b), (b, c), (c, a)] {
        let d = [e[0] - s[0], e[1] - s[1]];
        let len = d[0] * d[0] + d[1] * d[1];
        let k = if len > 0.0 {
            (((p[0] - s[0]) * d[0] + (p[1] - s[1]) * d[1]) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (x, y) = (s[0] + k * d[0], s[1] + k * d[1]);
        let off = (x - p[0]).hypot(y - p[1]);
        if off < best.0 {
            best = (off, [x, y, s[2] + k * (e[2] - s[2])]);
        }
    }
    best
}

/// Whether someone standing on a floor at `floor_z`, `off` units beside an
/// object that spans the heights `z`, can use it.
fn reaches(off: f32, floor_z: f32, z: [f32; 2]) -> bool {
    let eyes = floor_z + EYES;
    let up = (z[0] - eyes).max(eyes - z[1]).max(0.0);
    (off - INSET).max(0.0).hypot(up) <= REACH
}

/// Where an object is, in plan: at its origin, or, when its mesh (`outline`,
/// its placed corners) lies wholly farther from there than a hand reaches
/// ([`REACH`]), at the middle of its mesh. Some rooms are modelled in one
/// piece, and a desk or a screen of them keeps the room's origin.
pub(crate) fn seat(origin: [f32; 2], outline: &[[f64; 2]]) -> [f32; 2] {
    let bound = |axis: usize| {
        outline
            .iter()
            .map(|p| p[axis] as f32)
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], v| {
                [lo.min(v), hi.max(v)]
            })
    };
    let (x, y) = (bound(0), bound(1));
    let off = |v: f32, [lo, hi]: [f32; 2]| (lo - v).max(v - hi).max(0.0);
    let away = off(origin[0], x).hypot(off(origin[1], y));
    if away.is_finite() && away > REACH {
        [(x[0] + x[1]) / 2.0, (y[0] + y[1]) / 2.0]
    } else {
        origin
    }
}

/// The floor an object at `xy` spanning the heights `z` belongs to: of the
/// floors it can be used from, the nearest one at or under its lowest point
/// (a quarter step of slack), else the nearest one above it (an object in a
/// pit beside the walked floor).
pub(crate) fn home(surfaces: &[Surface], xy: [f32; 2], z: [f32; 2]) -> Home {
    const STEP: f32 = 16.0;
    let mut best: Option<((bool, f32), Option<usize>, f32)> = None;
    for s in surfaces {
        let (off, floor_z) = nearest_point(&s.corners, xy);
        if !(off.is_finite() && floor_z.is_finite()) || !reaches(off, floor_z, z) {
            continue;
        }
        let above = floor_z > z[0] + STEP;
        let key = (above, off.hypot(z[0] - floor_z));
        // A built floor wins a tie (a shared edge of two storeys).
        let better = best.as_ref().is_none_or(|(k, e, _)| {
            key.0
                .cmp(&k.0)
                .then(key.1.total_cmp(&k.1))
                .then(s.elevation.is_none().cmp(&e.is_none()))
                .is_lt()
        });
        if better {
            best = Some((key, s.elevation, floor_z));
        }
    }
    match best {
        Some((_, Some(elevation), floor_z)) => Home::On { elevation, floor_z },
        Some((_, None, floor_z)) => Home::NotBuilt { floor_z },
        None => Home::OutOfReach,
    }
}

/// [`home`], and for an object no floor reaches: the floor somebody sees it
/// from and goes to it. The navmesh is where the source's people walk; the
/// player also walks the ledge, the rubble or the pit beside it. That holds
/// for an object at most [`ASIDE`] beside the floor, no more than [`CLIMB`]
/// over it nor [`DROP`] under it, when nothing solid (`blocked`) is between
/// the eyes of who stands at the floor's nearest point and the object's
/// top. A merchant's chest under the floor stays out of reach.
pub(crate) fn home_in_sight(
    surfaces: &[Surface],
    xy: [f32; 2],
    z: [f32; 2],
    blocked: impl Fn([f32; 3], [f32; 3]) -> bool,
) -> Home {
    /// The floor points tried, nearest first.
    const TRIED: usize = 8;
    let found = home(surfaces, xy, z);
    if found != Home::OutOfReach || !(z[0].is_finite() && z[1].is_finite()) {
        return found;
    }
    let mut near: Vec<(f32, bool, [f32; 3], Option<usize>)> = surfaces
        .iter()
        .filter_map(|s| {
            let (off, at) = nearest_spot(&s.corners, xy);
            let up = z[0] - at[2];
            (off <= ASIDE && (-DROP..=CLIMB).contains(&up))
                .then(|| (off.hypot(up), s.elevation.is_none(), at, s.elevation))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    near.dedup_by(|a, b| a.2 == b.2);
    for (_, _, [x, y, floor_z], elevation) in near.into_iter().take(TRIED) {
        if !blocked([x, y, floor_z + EYES], [xy[0], xy[1], z[1]]) {
            return match elevation {
                Some(elevation) => Home::On { elevation, floor_z },
                None => Home::NotBuilt { floor_z },
            };
        }
    }
    Home::OutOfReach
}

/// Whether the segment from `a` to `b` meets the triangle `t`, from either
/// side.
pub(crate) fn crosses(a: [f32; 3], b: [f32; 3], t: &[[f32; 3]; 3]) -> bool {
    let v = |p: [f32; 3], q: [f32; 3]| [0, 1, 2].map(|i| f64::from(q[i]) - f64::from(p[i]));
    let cross = |p: [f64; 3], q: [f64; 3]| {
        [
            p[1] * q[2] - p[2] * q[1],
            p[2] * q[0] - p[0] * q[2],
            p[0] * q[1] - p[1] * q[0],
        ]
    };
    let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (way, e1, e2) = (v(a, b), v(t[0], t[1]), v(t[0], t[2]));
    let h = cross(way, e2);
    let det = dot(e1, h);
    if det.abs() < 1.0e-9 {
        return false;
    }
    let from = v(t[0], a);
    let u = dot(from, h) / det;
    let q = cross(from, e1);
    let w = dot(way, q) / det;
    let k = dot(e2, q) / det;
    u >= 0.0 && w >= 0.0 && u + w <= 1.0 && (0.0..=1.0).contains(&k)
}

/// Where an object may stand on one elevation ([`stand`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct Ground {
    /// The walked hexes that nothing stands on, by hex number.
    pub walked: Vec<bool>,
    /// The hexes of its doors and stair landings.
    pub ways: BTreeSet<i32>,
    /// The hexes objects were handed to; out of `walked`.
    pub taken: BTreeSet<i32>,
}

impl Ground {
    fn on(&self, hex: i32) -> bool {
        self.walked.get(hex as usize).copied().unwrap_or(false)
    }

    /// Whether a walked hex may be taken: no way's own hex nor the ring
    /// around it (where its exit grids lie and people arrive), and not the
    /// only way through ([`map_builder::parts_ground`]).
    fn free(&self, hex: i32) -> bool {
        self.on(hex)
            && !self.ways.contains(&hex)
            && !walk::neighbours(hex).any(|n| self.ways.contains(&n))
            && !map_builder::parts_ground(&self.walked, &[hex])
    }

    /// Whether a hex nobody walks is used from a walked one beside it.
    pub fn beside(&self, hex: i32) -> bool {
        !self.on(hex) && walk::neighbours(hex).any(|n| self.on(n))
    }

    /// Whether an object may stand on a hex as it is ([`stand`]).
    pub fn takes(&self, hex: i32) -> bool {
        (self.beside(hex) && !self.ways.contains(&hex)) || self.free(hex)
    }

    /// Whether an inner door may stand there: in the ground or beside it.
    pub fn joins(&self, hex: i32) -> bool {
        self.on(hex) || self.beside(hex)
    }
}

/// The hex an object whose source hex is `own` stands on.
///
/// It stays where it is when nobody walks that hex but one beside it is
/// walked (a wall, a desk: it closes nothing there), or when it is walked
/// ground it may take ([`Ground::free`]). Else it goes to the nearest walked
/// hex it may take, by `distance` (within `limit`), ties to the lowest
/// number; with none left (a shelf of small things on a landing), to the
/// nearest hex another object was handed to, which closes nothing more.
/// `None`: no such hex.
pub(crate) fn stand(
    own: i32,
    ground: &Ground,
    distance: impl Fn(i32) -> f64,
    limit: f64,
) -> Option<i32> {
    if ground.takes(own) {
        return Some(own);
    }
    let nearest = |hexes: &mut dyn Iterator<Item = i32>, fits: &dyn Fn(i32) -> bool| {
        let mut near: Vec<(f64, i32)> = hexes
            .map(|h| (distance(h), h))
            .filter(|(d, _)| *d <= limit)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.into_iter().map(|(_, h)| h).find(|h| fits(*h))
    };
    let mut walked = (0..ground.walked.len() as i32).filter(|h| ground.on(*h));
    nearest(&mut walked, &|h| ground.free(h))
        .or_else(|| nearest(&mut ground.taken.iter().copied(), &|h| ground.beside(h)))
}

/// The lowest height over the slice's floor at which an object spanning
/// `z` over its own floor at `floor_z` is handed down: its own height over
/// that floor when the cut keeps it there, else on the floor.
pub(crate) fn rise(cut: &map_slicer::InteriorSlice, z: [f32; 2], floor_z: f32) -> f32 {
    let up = (z[0] - floor_z).max(0.0);
    let hung = up + (z[1] - z[0]) > cut.cut_height && up > cut.hang_clearance;
    if up >= cut.cut_height || hung {
        0.0
    } else {
        up
    }
}

/// Whether a script's source has a block that runs when the object is used.
pub(crate) fn runs_when_used(source: &str) -> bool {
    has_block(source, &["onactivate"])
}

/// Whether it has one that runs when somebody walks into the object, hits it
/// or breaks it: a trap, a gas leak, a force field.
pub(crate) fn runs_when_touched(source: &str) -> bool {
    has_block(
        source,
        &[
            "ontrigger",
            "ontriggerenter",
            "ontriggerleave",
            "onhit",
            "onhitwith",
            "onmagiceffecthit",
            "ondestructionstagechange",
        ],
    )
}

fn has_block(source: &str, names: &[&str]) -> bool {
    source.lines().any(|line| {
        let mut words = line.split(';').next().unwrap_or("").split_whitespace();
        words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("begin"))
            && words
                .next()
                .is_some_and(|w| names.iter().any(|n| w.eq_ignore_ascii_case(n)))
    })
}

/// What a reference carries that a player or a script can miss.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// Its base has a script, and one that runs when it is used.
    pub script: bool,
    pub used: bool,
    /// One that runs when it is touched, hit or broken.
    pub touched: bool,
    /// Its base (an activator) is water to drink from.
    pub water: bool,
    /// A quest target, script, condition or package names the reference.
    pub named: bool,
    pub lock: bool,
    /// Its base (a container) holds items.
    pub items: bool,
}

/// Whether an activator works only by touch, a hit or its breaking: a trap,
/// a cloud of gas.
pub(crate) fn is_trap(kind: &str, f: Facts) -> bool {
    kind == "ACTI" && f.touched && !(f.used || f.named || f.water)
}

/// Whether leaving a reference of this kind off the map loses something: a
/// terminal or talking activator; a container with items, a script, a lock
/// or a name; an inner door; an activator or furniture that is used, touched
/// or named, or gives water; an item that is named. Scenery and decoration
/// (a lamp, an empty desk) lose nothing.
pub(crate) fn missed(kind: &str, item: bool, f: Facts) -> bool {
    match kind {
        "TERM" | "TACT" | "DOOR" => true,
        "CONT" => f.items || f.script || f.lock || f.named,
        "ACTI" | "FURN" => f.used || f.named || f.touched || f.water,
        _ => item && f.named,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square floor, `side` wide, its low corner at `at`.
    fn floor(at: [f32; 3], side: f32, elevation: Option<usize>) -> [Surface; 2] {
        let [x, y, z] = at;
        let c = |dx: f32, dy: f32| [x + dx * side, y + dy * side, z];
        [
            [c(0.0, 0.0), c(1.0, 0.0), c(1.0, 1.0)],
            [c(0.0, 0.0), c(1.0, 1.0), c(0.0, 1.0)],
        ]
        .map(|corners| Surface { corners, elevation })
    }

    fn on(elevation: usize, floor_z: f32) -> Home {
        Home::On { elevation, floor_z }
    }

    #[test]
    fn an_object_modelled_far_from_its_origin_is_where_its_mesh_is() {
        let around = |x: f64, y: f64| {
            [[-20.0, -50.0], [20.0, -50.0], [20.0, 50.0], [-20.0, 50.0]]
                .map(|[a, b]: [f64; 2]| [x + a, y + b])
        };
        assert_eq!(seat([100.0, 0.0], &around(100.0, 0.0)), [100.0, 0.0]);
        // Beside its origin, within reach: a door on its hinge, a screen.
        assert_eq!(seat([0.0, 0.0], &around(170.0, 0.0)), [0.0, 0.0]);
        // The controls of a dome, whose origin is the dome's middle.
        assert_eq!(seat([0.0, 0.0], &around(0.0, -760.0)), [0.0, -760.0]);
        assert_eq!(seat([5.0, 5.0], &[]), [5.0, 5.0]);
        // From there it has a floor; from its origin it has none.
        let booth = floor([-100.0, -900.0, 216.0], 200.0, Some(1));
        let dome = floor([-400.0, -400.0, 0.0], 800.0, Some(0));
        let surfaces = [booth, dome].concat();
        let z = [276.0, 292.0];
        assert_eq!(home(&surfaces, [0.0, 0.0], z), Home::OutOfReach);
        assert_eq!(home(&surfaces, [0.0, -760.0], z), on(1, 216.0));
    }

    #[test]
    fn an_object_belongs_to_the_floor_under_it() {
        // Two storeys over each other, and a landing of the upper one
        // beside them, 190 under it.
        let surfaces: Vec<Surface> = [
            floor([0.0, 0.0, 0.0], 1000.0, Some(0)),
            floor([0.0, 0.0, 384.0], 1000.0, Some(1)),
            floor([1100.0, 0.0, 194.0], 300.0, Some(1)),
        ]
        .concat();
        // On the landing: its own floor, not the storey's height.
        assert_eq!(
            home(&surfaces, [1200.0, 100.0], [240.0, 290.0]),
            on(1, 194.0)
        );
        // High on the lower storey's wall, just under the upper floor.
        assert_eq!(home(&surfaces, [500.0, 1040.0], [250.0, 300.0]), on(0, 0.0));
        // On the upper floor.
        assert_eq!(
            home(&surfaces, [500.0, 500.0], [384.0, 420.0]),
            on(1, 384.0)
        );
        // In a pit beside the landing: nothing under it is walked.
        assert_eq!(
            home(&surfaces, [1450.0, 100.0], [150.0, 190.0]),
            on(1, 194.0)
        );
    }

    #[test]
    fn a_hidden_chest_and_a_storey_not_built_are_told_apart() {
        let surfaces: Vec<Surface> = [
            floor([0.0, 0.0, 0.0], 1000.0, Some(0)),
            floor([0.0, 0.0, 600.0], 1000.0, None),
        ]
        .concat();
        // A merchant's chest under the floor, and one in the void.
        for (xy, z) in [
            ([500.0, 500.0], [-140.0, -90.0]),
            ([1300.0, 500.0], [0.0, 50.0]),
            ([500.0, 500.0], [300.0, 330.0]),
        ] {
            assert_eq!(home(&surfaces, xy, z), Home::OutOfReach, "{xy:?} {z:?}");
        }
        assert_eq!(
            home(&surfaces, [500.0, 500.0], [640.0, 700.0]),
            Home::NotBuilt { floor_z: 600.0 }
        );
        assert_eq!(home(&[], [0.0, 0.0], [0.0, 10.0]), Home::OutOfReach);
    }

    #[test]
    fn it_stands_beside_the_ground_or_on_a_hex_that_closes_nothing() {
        let hex = |row: i32, column: i32| row * 200 + column;
        // Two rooms and a one-hex corridor between them along a row.
        let mut walked = vec![false; 40_000];
        for row in 95..106 {
            for column in (80..91).chain(100..111) {
                walked[hex(row, column) as usize] = true;
            }
        }
        for column in 91..100 {
            walked[hex(100, column) as usize] = true;
        }
        let far = |from: i32| {
            move |h: i32| {
                let d = |v: i32| f64::from(v);
                d(h / 200 - from / 200).hypot(d(h % 200 - from % 200))
            }
        };
        let mut ground = Ground {
            walked,
            ..Ground::default()
        };
        // On the wall of a room: it stays, used from beside it.
        let wall = hex(94, 85);
        assert_eq!(stand(wall, &ground, far(wall), 4.0), Some(wall));
        assert!(ground.joins(wall) && !ground.joins(hex(90, 85)));
        // In the room: it stays.
        let room = hex(100, 85);
        assert_eq!(stand(room, &ground, far(room), 4.0), Some(room));
        // In the corridor: it would close the only way, so it moves off it.
        let corridor = hex(100, 92);
        let to = stand(corridor, &ground, far(corridor), 6.0).unwrap();
        assert!(ground.on(to) && !map_builder::parts_ground(&ground.walked, &[to]));
        assert!(to % 200 <= 90, "{to}");
        // Nothing near enough: nowhere.
        let middle = hex(100, 95);
        assert_eq!(stand(middle, &ground, far(middle), 2.0), None);
        // Neither a door's hex nor the ring its exit grids take.
        ground.ways.insert(room);
        let to = stand(room, &ground, far(room), 4.0).unwrap();
        assert!(
            to != room && !walk::neighbours(room).any(|n| n == to),
            "{to}"
        );
        ground.ways.insert(wall);
        assert_ne!(stand(wall, &ground, far(wall), 4.0), Some(wall));
        // A hex another object took is not ground any more.
        ground.walked[to as usize] = false;
        assert_ne!(stand(room, &ground, far(room), 4.0), Some(to));
        // Nothing free near the corridor, but another object stands there.
        ground.walked[middle as usize] = false;
        ground.taken.insert(middle);
        ground.ways.insert(hex(100, 97));
        let next = hex(100, 96);
        assert_eq!(stand(next, &ground, far(next), 1.0), Some(middle));
    }

    #[test]
    fn it_keeps_its_height_over_its_floor_when_the_cut_allows() {
        let cut = map_slicer::InteriorSlice::at(1000.0);
        assert_eq!(rise(&cut, [1580.0, 1630.0], 1500.0), 80.0);
        assert_eq!(rise(&cut, [1490.0, 1530.0], 1500.0), 0.0);
        // Hanging from the cut, or above it: on the floor.
        assert_eq!(rise(&cut, [1680.0, 1730.0], 1500.0), 0.0);
        assert_eq!(rise(&cut, [1720.0, 1730.0], 1500.0), 0.0);
    }

    #[test]
    fn an_object_off_the_navmesh_is_had_from_where_it_is_seen() {
        // A floor of 400 by 400 at z 0, and ones that are not built.
        let floor = |x: f32, z: f32, elevation| {
            [
                [[x, 0.0, z], [x + 400.0, 0.0, z], [x + 400.0, 400.0, z]],
                [[x, 0.0, z], [x + 400.0, 400.0, z], [x, 400.0, z]],
            ]
            .map(|corners| Surface { corners, elevation })
        };
        let built = floor(0.0, 0.0, Some(1));
        let open = |_: [f32; 3], _: [f32; 3]| false;
        let on = Home::On {
            elevation: 1,
            floor_z: 0.0,
        };
        // On a ledge 260 beside it; in a pit under its edge.
        for (x, z) in [(660.0, 40.0), (400.0, -160.0)] {
            let z = [z, z + 10.0];
            assert_eq!(home(&built, [x, 200.0], z), Home::OutOfReach);
            assert_eq!(home_in_sight(&built, [x, 200.0], z, open), on);
            assert_eq!(
                home_in_sight(&built, [x, 200.0], z, |_, _| true),
                Home::OutOfReach
            );
        }
        // Too far aside, too high, too deep.
        for (x, z) in [(710.0, 40.0), (500.0, 290.0), (400.0, -260.0)] {
            assert_eq!(
                home_in_sight(&built, [x, 200.0], [z, z + 10.0], open),
                Home::OutOfReach
            );
        }
        // Seen past the nearer floor's wall from the other one.
        let both = [built, floor(900.0, 0.0, None)].concat();
        let wall = |a: [f32; 3], _: [f32; 3]| a[0] > 800.0;
        assert_eq!(home_in_sight(&both, [660.0, 200.0], [0.0, 10.0], wall), on);
        let near = home_in_sight(&both, [660.0, 200.0], [0.0, 10.0], open);
        assert_eq!(near, Home::NotBuilt { floor_z: 0.0 });
    }

    #[test]
    fn a_segment_crosses_a_triangle_between_its_ends() {
        let t = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        assert!(crosses([2.0, 2.0, 5.0], [2.0, 2.0, -5.0], &t));
        assert!(crosses([2.0, 2.0, -5.0], [2.0, 2.0, 5.0], &t));
        assert!(!crosses([2.0, 2.0, 5.0], [2.0, 2.0, 1.0], &t));
        assert!(!crosses([8.0, 8.0, 5.0], [8.0, 8.0, -5.0], &t));
        assert!(!crosses([2.0, 2.0, 5.0], [9.0, 2.0, 5.0], &t));
    }

    #[test]
    fn decoration_is_not_missed() {
        let plain = Facts::default();
        let named = Facts {
            named: true,
            ..plain
        };
        let blinks = Facts {
            script: true,
            ..plain
        };
        for kind in ["CONT", "ACTI", "FURN", "STAT", "MISC"] {
            assert!(!missed(kind, kind == "MISC", plain), "{kind}");
        }
        for kind in ["CONT", "DOOR", "ACTI", "FURN", "MISC"] {
            assert!(missed(kind, kind == "MISC", named), "{kind}");
        }
        assert!(!missed("STAT", false, named));
        assert!(!missed("ACTI", false, blinks));
        // A plain inner door opens by hand; a trap, and water to drink.
        assert!(missed("DOOR", false, plain));
        let trap = Facts {
            touched: true,
            ..blinks
        };
        let sink = Facts {
            water: true,
            ..plain
        };
        assert!(missed("ACTI", false, trap) && missed("ACTI", false, sink));
        assert!(is_trap("ACTI", trap) && !is_trap("ACTI", sink));
        assert!(!missed("STAT", false, sink));
        assert!(missed("TERM", false, plain) && missed("TACT", false, plain));
        assert!(runs_when_touched("begin OnTriggerEnter player\nend"));
        assert!(!runs_when_touched("begin OnActivate\nend ; begin OnHit"));
        assert!(runs_when_used(
            "scn X\nshort a\n Begin OnActivate player\nend"
        ));
        assert!(!runs_when_used(
            "scn X\nbegin GameMode ; begin OnActivate\nend"
        ));
    }
}
