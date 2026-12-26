//! Where somebody stands on a placed thing that a step sets off (a trip wire,
//! a pressure plate; contracts 14.187): on the hexes under its model.

use std::collections::BTreeSet;

use map_builder::walk::Frame;
use transpile::ir::TriggerBox;
use transpile::lowered::Tread;
use transpile::source::SourceTrodden;
use vault_formats::HexGrid;

use crate::placements::{TriggerBounds, project_box};

/// How far a thing may reach above its place, in game units, for people to
/// walk over it: a trip wire does by 17, a bear trap by 16, a baby carriage
/// by 45, a terminal by 37.
const LOW: i64 = 32;

/// The frame all maps share but for their window: only directions and hexes
/// matter here.
pub fn frame() -> Option<Frame> {
    let calibration = foundry_render::Calibration::default();
    let projection = foundry_render::Projection::new(&calibration).ok()?;
    let window = mir::ground::MapWindow::from_center([0.0, 0.0], projection.tile_units());
    Frame::new(&window, &projection).ok()
}

/// What a step on a thing means beside its script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// It breaks, and a hand disarms it.
    Bomb,
    /// Its script hears steps and weapons: gas. Nothing solid, people and
    /// shots go through it (contracts 14.229).
    Cloud,
}

/// The hexes that are on things, with the frame they are read in.
pub struct Treads(Frame);

impl Treads {
    /// `None` without a frame.
    pub fn new() -> Option<Self> {
        frame().map(Self)
    }

    /// Of the thing on `hex` of a map turned by `turn` degrees, with `ground`
    /// to walk on.
    ///
    /// One that lies low is no obstacle, nor is a cloud. One that does not reach the next hex
    /// is on its own alone: a hand reaches it from beside. Any other is on
    /// the hexes its bounds cover as a volume's box does ([`project_box`]).
    /// When nobody can stand on any of those (a desk, a closed door), or it has
    /// no bounds, a step is on it on its own hex and those beside; but not on a
    /// [`Kind::Bomb`], which a hand could then never disarm (`None`).
    pub fn of(
        &self,
        thing: &SourceTrodden,
        hex: u32,
        turn: f64,
        ground: &BTreeSet<u32>,
        kind: Kind,
    ) -> Option<Tread> {
        let flat = i64::from(thing.top) * i64::from(thing.scale) <= LOW * 1000;
        let low = flat || kind == Kind::Cloud;
        let on = |radius, sides| Tread { radius, sides, low };
        let beside = (kind != Kind::Bomb).then_some(on(1, None));
        let Some(sides) = self.sides(thing, hex, turn) else {
            return beside;
        };
        // The map stage counts the hex of a low thing as closed: it is not.
        let open = |h: &i32| ground.contains(&(*h as u32)) || low && *h == hex as i32;
        if !self.reaches_next(thing, hex) {
            return if open(&(hex as i32)) {
                Some(on(0, None))
            } else {
                beside
            };
        }
        let covered: Vec<i32> = (0..40_000).filter(|h| sides.covers(*h)).collect();
        if !covered.iter().any(open) {
            return beside;
        }
        let far = |h: &i32| HexGrid::lattice_distance(hex as i32, *h).ok();
        let radius = covered.iter().filter_map(far).max().unwrap_or(0) as u32;
        Some(on(radius, Some(sides)))
    }

    /// Whether the thing's longer half is as long as the way from `hex` to
    /// the nearest one beside it.
    fn reaches_next(&self, thing: &SourceTrodden, hex: u32) -> bool {
        let at = |hex: i32| Some(self.0.source_of_tile(self.0.hex_centre_tile(hex)?));
        let own = at(hex as i32);
        let next = (0..6).filter_map(|side| {
            let ([x, y], [u, v]) = (own?, at(HexGrid::neighbor(hex as i32, side).ok()??)?);
            Some((x - u).hypot(y - v))
        });
        let half = |[least, most]: [i32; 2]| f64::from(most - least) / 2.0;
        let long = thing.bounds.map(half).into_iter().fold(0.0, f64::max);
        long * f64::from(thing.scale) / 1000.0 >= next.fold(f64::INFINITY, f64::min)
    }

    fn sides(&self, thing: &SourceTrodden, hex: u32, turn: f64) -> Option<TriggerBox> {
        let half = thing
            .bounds
            .map(|[least, most]| (most - least) as f32 / 2.0);
        if half.iter().any(|h| *h <= 0.0) {
            return None;
        }
        let scale = thing.scale as f32 / 1000.0;
        let yaw = f64::from(thing.turn) / 1000.0 + turn.to_radians();
        let (sin, cos) = yaw.sin_cos();
        let middle = |[least, most]: [i32; 2]| f64::from(least + most) / 2.0 * f64::from(scale);
        let [x, y] = thing.bounds.map(middle);
        let frame = &self.0;
        let at = frame.source_of_tile(frame.hex_centre_tile(i32::try_from(hex).ok()?)?);
        // A turn is clockwise, seen from above.
        let centre = [at[0] + x * cos + y * sin, at[1] - x * sin + y * cos];
        let bounds = TriggerBounds {
            shape: "box",
            half: [half[0], half[1], 0.0],
        };
        let mut covered = project_box(frame, centre.map(|v| v as f32), yaw as f32, scale, bounds)?;
        for side in &mut covered.sides {
            *side = one_row(*side);
        }
        Some(covered)
    }
}

/// A pair of sides less than a hex apart, a wire's, as one unbroken row of
/// hexes. Widened as a volume's, a wire that runs between two rows covers
/// both, and who comes to disarm it treads on it on the way. The strip is as
/// wide as the longest step across it and holds one of its two edges: no
/// step passes over it, and none of two hexes as near is in it twice.
fn one_row([a, b, c, d]: [i32; 4]) -> [i32; 4] {
    let step = (2 * b).abs().max((a + b).abs()).max((a - b).abs());
    if d >= step {
        return [a, b, c, d];
    }
    // Twice as fine: `-step < 2 * x + 1 <= step` for a whole `x`.
    [2 * a, 2 * b, 2 * c + 1, step]
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: u32 = 20_100;

    fn wire(turn: i32) -> SourceTrodden {
        SourceTrodden {
            turn,
            scale: 1000,
            bounds: [[-14, 8], [-152, 150]],
            top: 17,
        }
    }

    fn covered(tread: &Tread) -> BTreeSet<u32> {
        let sides = tread.sides.expect("a box");
        (0..40_000).filter(|h| sides.covers(*h as i32)).collect()
    }

    fn everywhere() -> BTreeSet<u32> {
        (0..40_000).collect()
    }

    fn beside(hex: u32) -> Vec<u32> {
        let next = |side| HexGrid::neighbor(hex as i32, side).ok().flatten();
        (0..6).filter_map(next).map(|h| h as u32).collect()
    }

    #[test]
    fn a_wire_covers_its_length_and_nobody_steps_over_it() {
        let treads = Treads::new().expect("a frame");
        let ground = everywhere();
        let of = |wire, turn| {
            treads
                .of(&wire, HEX, turn, &ground, Kind::Bomb)
                .expect("a tread")
        };
        let north = of(wire(0), 0.0);
        let hexes = covered(&north);
        assert!(hexes.contains(&HEX) && hexes.len() >= 3, "{hexes:?}");
        assert!(north.radius >= 1 && north.radius <= 6, "{north:?}");
        // A map turned one way and the wire the other: the same hexes.
        assert_eq!(covered(&of(wire(-1571), 90.0)), hexes);
        // Lying across, it covers others.
        assert_ne!(covered(&of(wire(1571), 0.0)), hexes);
        // However it lies, a hand reaches it from a hex it does not cover.
        for turn in (0..3142).step_by(50) {
            let hexes = covered(&of(wire(turn), 0.0));
            let free = beside(HEX).iter().filter(|h| !hexes.contains(h)).count();
            assert!(free >= 4, "turned by {turn}: {hexes:?}");
            // Nobody steps over it: the hexes on it hang together, and no step
            // leads from one side of its middle to the other.
            let own: BTreeSet<u32> = beside(HEX).into_iter().collect();
            let mut side = BTreeSet::from([*own.iter().find(|h| !hexes.contains(h)).expect("one")]);
            while let Some(next) = own.iter().find(|h| {
                !hexes.contains(h)
                    && !side.contains(h)
                    && beside(**h).iter().any(|n| side.contains(n))
            }) {
                side.insert(*next);
            }
            assert!(
                side.len() < free,
                "turned by {turn}: a way round in {hexes:?}"
            );
        }
    }

    /// A bear trap, whose own hex the map stage closed: on it and not beside
    /// it, however it lies, or nobody could disarm it.
    #[test]
    fn a_low_thing_is_stepped_on_where_it_lies() {
        let treads = Treads::new().expect("a frame");
        let mut ground = everywhere();
        ground.remove(&HEX);
        for turn in (0..3142).step_by(50) {
            let trap = SourceTrodden {
                turn,
                scale: 1000,
                bounds: [[-49, 49], [-32, 32]],
                top: 16,
            };
            let tread = treads
                .of(&trap, HEX, 0.0, &ground, Kind::Bomb)
                .expect("a tread");
            assert_eq!((tread.radius, tread.sides, tread.low), (0, None, true));
        }
    }

    #[test]
    fn a_thing_nobody_can_stand_on_is_reached_from_beside() {
        let treads = Treads::new().expect("a frame");
        let mut desk = wire(0);
        desk.top = 37;
        let shut = BTreeSet::new();
        let tread = treads
            .of(&desk, HEX, 0.0, &shut, Kind::Plain)
            .expect("a tread");
        assert_eq!((tread.radius, tread.sides, tread.low), (1, None, false));
        // Who comes to disarm a bomb does not set it off by coming.
        assert_eq!(treads.of(&desk, HEX, 0.0, &shut, Kind::Bomb), None);
        // Its size counts: a small one is low.
        desk.scale = 800;
        assert!(
            treads
                .of(&desk, HEX, 0.0, &shut, Kind::Plain)
                .is_some_and(|t| t.low)
        );
        // Neither does one whose own hex alone is closed, and one that hangs
        // over open ground is stepped under there only.
        let bunch = SourceTrodden {
            turn: 0,
            scale: 1000,
            bounds: [[-9, 10], [-11, 7]],
            top: 103,
        };
        let mut ground = everywhere();
        let under = treads.of(&bunch, HEX, 0.0, &ground, Kind::Bomb);
        assert_eq!(
            under.map(|t| (t.radius, t.sides, t.low)),
            Some((0, None, false))
        );
        ground.remove(&HEX);
        assert_eq!(treads.of(&bunch, HEX, 0.0, &ground, Kind::Bomb), None);
        let door = treads.of(&bunch, HEX, 0.0, &ground, Kind::Plain);
        assert_eq!(door.map(|t| (t.radius, t.sides)), Some((1, None)));
        let mut flat = wire(0);
        flat.bounds = [[0, 0], [0, 0]];
        let tread = treads.of(&flat, HEX, 0.0, &everywhere(), Kind::Plain);
        assert_eq!(tread.map(|t| t.radius), Some(1));
    }

    /// Gas stands high and is no obstacle all the same.
    #[test]
    fn a_cloud_blocks_nobody() {
        let treads = Treads::new().expect("a frame");
        let gas = SourceTrodden {
            turn: 0,
            scale: 1000,
            bounds: [[-156, 156], [-156, 156]],
            top: 128,
        };
        // The map stage closed its hex.
        let mut ground = everywhere();
        ground.remove(&HEX);
        let of = |kind| treads.of(&gas, HEX, 0.0, &ground, kind).expect("a tread");
        let (cloud, solid) = (of(Kind::Cloud), of(Kind::Plain));
        assert!(cloud.low && !solid.low);
        assert_eq!((cloud.radius, cloud.sides), (solid.radius, solid.sides));
        assert!(cloud.radius > 1);
    }
}
