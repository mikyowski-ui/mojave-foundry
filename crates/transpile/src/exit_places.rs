//! Nobody is sent to stand on an exit (contracts 14.177).
//!
//! The hero leaves a map by stepping onto an exit grid, and a person who
//! stands on it is in the way: the engine lets nobody onto a taken hex. A
//! door in the source is wide enough to lean beside; here its exit is often
//! a single hex, and a marker by the door lies on just that one.
//!
//! Nor on a door (14.180). A package may name one as its place; closed, no
//! critter stands on its hex, and one placed there takes no part in a fight.
//!
//! So when a package sends somebody to an exit hex or a door's, he goes to
//! the nearest hex beside it instead ([`Exits::beside`]), of a door on the
//! side he comes from. It is only his goal
//! that moves: the marker stays for everything else that asks where it is.
//! Places at an exit he is to leave by ([`Place::exit_to`]) stay, and so do
//! the hexes a copy comes and goes by ([`crate::ir::SlotPresence`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vault_formats::geometry::HexGrid;

use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{ActorRun, Anchor, HexAt, Place, PlacedKind, SimId, SimKind};

/// The farthest a goal is moved, in steps.
pub const FARTHEST: u32 = 10;

/// The six neighbours of a hex, those it has.
fn neighbours(hex: u32) -> impl Iterator<Item = u32> {
    (0..6u8).filter_map(move |d| {
        let n = HexGrid::neighbor(hex as i32, d).ok().flatten()?;
        u32::try_from(n).ok()
    })
}

/// Why nobody stands on a hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// It is an exit's.
    Exit,
    /// A door is on it.
    Door,
}

/// One elevation of a map that has exits or doors.
#[derive(Debug, Clone, Default)]
struct Floor {
    exits: BTreeSet<u32>,
    doors: BTreeSet<u32>,
    walkable: BTreeSet<u32>,
    /// Where somebody or something is placed.
    taken: BTreeSet<u32>,
}

impl Floor {
    /// Why nobody is to stand on `hex`, if so.
    fn reason(&self, hex: u32) -> Option<Reason> {
        if self.exits.contains(&hex) {
            Some(Reason::Exit)
        } else {
            self.doors.contains(&hex).then_some(Reason::Door)
        }
    }

    /// The hexes round the door `door` on the side somebody comes from who
    /// is at `home`: those he reaches without passing it, through other
    /// doors if need be. All of them when he reaches none, or every one.
    fn side(&self, door: u32, home: Option<u32>) -> BTreeSet<u32> {
        let round: BTreeSet<u32> = neighbours(door)
            .filter(|n| self.walkable.contains(n))
            .collect();
        let Some(home) = home.filter(|h| *h != door) else {
            return round;
        };
        let mut seen = BTreeSet::from([home]);
        let mut queue = VecDeque::from([home]);
        while let Some(hex) = queue.pop_front() {
            for n in neighbours(hex) {
                let open = self.walkable.contains(&n) || self.doors.contains(&n);
                if n != door && open && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        let his: BTreeSet<u32> = round.intersection(&seen).copied().collect();
        if his.is_empty() { round } else { his }
    }

    /// Whether somebody standing on `hex` parts the ground round it.
    fn parts(&self, hex: u32) -> bool {
        let open: Vec<bool> = (0..6u8)
            .map(|d| {
                HexGrid::neighbor(hex as i32, d)
                    .ok()
                    .flatten()
                    .is_some_and(|n| self.walkable.contains(&(n as u32)))
            })
            .collect();
        let pieces = (0..6).filter(|i| open[*i] && !open[(i + 5) % 6]).count();
        pieces > 1
    }

    /// Whether every exit beside `hex` can still be stepped onto from
    /// another hex with somebody standing on this one.
    fn leaves_a_way(&self, hex: u32) -> bool {
        neighbours(hex)
            .filter(|n| self.exits.contains(n))
            .all(|exit| {
                neighbours(exit)
                    .any(|n| n != hex && self.walkable.contains(&n) && !self.exits.contains(&n))
            })
    }

    /// The nearest hex on foot from an exit hex or a door's to stand on, but
    /// for `others`: no exit, no door, nothing placed on it, and with a way
    /// left to the exits beside it; one that parts no ground first. Of a
    /// door on the side of `home`.
    fn beside(&self, from: u32, others: &BTreeSet<u32>, home: Option<u32>) -> Option<u32> {
        let mut seen = BTreeSet::from([from]);
        let mut queue = VecDeque::from([(from, 0)]);
        if self.reason(from) == Some(Reason::Door) {
            queue = self.side(from, home).into_iter().map(|n| (n, 1)).collect();
            seen.extend(queue.iter().map(|(n, _)| *n));
        }
        let mut found: Option<(bool, u32, u32)> = None;
        while let Some((hex, steps)) = queue.pop_front() {
            let stands = self.reason(hex).is_none()
                && !self.taken.contains(&hex)
                && !others.contains(&hex)
                && !crate::packages::on_rim(hex)
                && self.leaves_a_way(hex);
            if stands {
                let this = (self.parts(hex), steps, hex);
                found = Some(found.map_or(this, |f| f.min(this)));
            }
            if steps < FARTHEST {
                for n in neighbours(hex) {
                    if self.walkable.contains(&n) && seen.insert(n) {
                        queue.push_back((n, steps + 1));
                    }
                }
            }
        }
        found.map(|(_, _, hex)| hex)
    }
}

/// The exits and doors of the slice's maps, with the ground beside them.
#[derive(Debug, Clone, Default)]
pub struct Exits {
    floors: BTreeMap<(String, u8), Floor>,
}

impl Exits {
    /// Of [`crate::ir::SimSlice::exit_hexes`] and the placed doors; empty
    /// without them.
    #[must_use]
    pub fn of(slice: &crate::ir::SimSlice) -> Self {
        let mut floors: BTreeMap<(String, u8), Floor> = BTreeMap::new();
        for (map, hexes) in &slice.exit_hexes {
            for at in hexes {
                let floor = floors.entry((map.clone(), at.elevation)).or_default();
                floor.exits.insert(at.hex);
            }
        }
        for o in &slice.placement.objects {
            if o.kind == PlacedKind::Door {
                let floor = floors.entry((o.map.clone(), o.elevation)).or_default();
                floor.doors.insert(o.hex);
            }
        }
        for (map, masks) in &slice.walkable {
            for mask in masks {
                if let Some(floor) = floors.get_mut(&(map.clone(), mask.elevation)) {
                    floor.walkable.extend(&mask.hexes);
                }
            }
        }
        for o in slice.placement.objects.iter().filter(|o| !o.marker) {
            if let Some(floor) = floors.get_mut(&(o.map.clone(), o.elevation)) {
                floor.taken.insert(o.hex);
            }
        }
        Self { floors }
    }

    fn on(&self, map: &str, at: HexAt) -> Option<&Floor> {
        self.floors
            .get(&(map.to_owned(), at.elevation))
            .filter(|f| f.reason(at.hex).is_some())
    }

    /// Whether the hex is an exit's or a door's, and which.
    #[must_use]
    pub fn holds(&self, map: &str, at: HexAt) -> Option<Reason> {
        self.on(map, at)?.reason(at.hex)
    }

    /// Where somebody sent to an exit hex or a door's stands instead, on
    /// none of `others`; `homes` is where he is placed. `None`: nowhere
    /// within [`FARTHEST`] steps.
    #[must_use]
    pub fn beside(
        &self,
        map: &str,
        at: HexAt,
        others: &[HexAt],
        homes: &[(String, HexAt)],
    ) -> Option<HexAt> {
        let home = homes
            .iter()
            .find(|(on, home)| on == map && home.elevation == at.elevation)
            .map(|(_, home)| home.hex);
        let others = others
            .iter()
            .filter(|o| o.elevation == at.elevation)
            .map(|o| o.hex)
            .collect();
        let hex = self.on(map, at)?.beside(at.hex, &others, home)?;
        Some(HexAt {
            elevation: at.elevation,
            hex,
        })
    }
}

/// A goal on an exit or a door, and where it went.
type Moved = BTreeSet<(String, HexAt, Reason, Option<HexAt>)>;

/// Moves each of `points` that is on an exit or a door; no two that were
/// apart meet.
fn move_points(
    exits: &Exits,
    map: &str,
    points: &mut [HexAt],
    homes: &[(String, HexAt)],
    moved: &mut Moved,
) {
    let mut went: BTreeMap<HexAt, HexAt> = BTreeMap::new();
    for i in 0..points.len() {
        let at = points[i];
        let Some(reason) = exits.holds(map, at) else {
            continue;
        };
        let to = went
            .get(&at)
            .copied()
            .or_else(|| exits.beside(map, at, points, homes));
        moved.insert((map.to_owned(), at, reason, to));
        if let Some(to) = to {
            went.insert(at, to);
            points[i] = to;
        }
    }
}

/// The hex of a place's anchor when it never moves.
fn fixed(pass: &Pass<'_>, place: &Place) -> Option<HexAt> {
    match &place.anchor {
        Anchor::Hex(at) => Some(*at),
        Anchor::Ref(r) => pass
            .placed
            .get(r)?
            .iter()
            .find(|o| o.map == place.map)
            .filter(|o| o.kind != PlacedKind::Critter)
            .map(|o| HexAt {
                elevation: o.elevation,
                hex: o.hex,
            }),
        Anchor::Editor | Anchor::Current | Anchor::Player => None,
    }
}

/// Takes the goals of an actor's packages off the exits and doors, and says
/// so. `homes`: where the actor is placed.
pub(crate) fn clear(
    pass: &mut Pass<'_>,
    exits: &Exits,
    homes: &[(String, HexAt)],
    run: &mut ActorRun,
) {
    if exits.floors.is_empty() {
        return;
    }
    let mut moved = Moved::new();
    for slot in &mut run.slots {
        let own = slot.own.iter_mut().flat_map(|own| own.places.iter_mut());
        for place in slot.places.iter_mut().chain(own) {
            if place.exit_to.is_some() {
                continue;
            }
            if let Some(at) = fixed(pass, place).filter(|at| exits.holds(&place.map, *at).is_some())
            {
                let mut goal = [at];
                move_points(exits, &place.map, &mut goal, homes, &mut moved);
                if goal[0] != at {
                    place.anchor = Anchor::Hex(goal[0]);
                }
            }
            move_points(exits, &place.map, &mut place.candidates, homes, &mut moved);
            move_points(exits, &place.map, &mut place.patrol, homes, &mut moved);
        }
        for leg in &mut slot.legs {
            move_points(exits, &leg.map, &mut leg.points, homes, &mut moved);
        }
    }
    let name = pass
        .module
        .actors
        .get(&run.base)
        .and_then(|a| a.editor_id.clone())
        .unwrap_or_else(|| run.base.to_string());
    for (map, at, reason, to) in moved {
        let what = match reason {
            Reason::Exit => "exit hex",
            Reason::Door => "the door's hex",
        };
        let from = format!(
            "{map}, elevation {}: a goal on {what} {}",
            at.elevation, at.hex
        );
        let diag = match to {
            Some(to) => {
                let steps = HexGrid::lattice_distance(at.hex as i32, to.hex as i32).unwrap_or(0);
                Diag::note(
                    Category::ExitPlace,
                    format!("{from} is moved to {}, {steps} hexes off", to.hex),
                )
            }
            None => Diag::warning(
                Category::ExitPlace,
                format!("{from} stays: no hex to stand on within {FARTHEST} steps"),
            ),
        };
        pass.diag(
            diag.owned_by(&SimId::of(SimKind::Actor, &run.base))
                .about(name.clone()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXIT: u32 = 100 * 200 + 100;

    /// Open ground in columns 95 to 105 of rows 100 and on, the exit in its
    /// first row.
    fn floor() -> Floor {
        let row = |r: u32| (95..=105).map(move |c| r * 200 + c);
        Floor {
            exits: BTreeSet::from([EXIT]),
            doors: BTreeSet::new(),
            walkable: (100..106).flat_map(row).collect(),
            taken: BTreeSet::new(),
        }
    }

    #[test]
    fn he_stands_beside_the_exit_and_not_on_it() {
        let floor = floor();
        let to = floor.beside(EXIT, &BTreeSet::new(), None).unwrap();
        assert!(neighbours(EXIT).any(|n| n == to), "{to}");
        // Not where another stands.
        let next = floor.beside(EXIT, &BTreeSet::from([to]), None).unwrap();
        assert!(next != to && next != EXIT);
    }

    #[test]
    fn he_does_not_stand_on_the_only_way_to_the_exit() {
        let mut floor = floor();
        // Of the exit's neighbours one is left: the way in.
        let way = neighbours(EXIT).find(|n| *n > EXIT + 100).unwrap();
        for n in neighbours(EXIT).filter(|n| *n != way) {
            floor.walkable.remove(&n);
        }
        let to = floor.beside(EXIT, &BTreeSet::new(), None).unwrap();
        assert!(to != way && to != EXIT, "{to}");
    }

    #[test]
    fn with_nowhere_to_stand_he_stays() {
        let mut floor = floor();
        floor.walkable = BTreeSet::from([EXIT]);
        assert_eq!(floor.beside(EXIT, &BTreeSet::new(), None), None);
    }

    /// Two rooms, a wall between them in row 103, and a door in it.
    #[test]
    fn of_a_door_he_stands_on_his_own_side() {
        let door = 103 * 200 + 100;
        let mut floor = floor();
        floor.exits.clear();
        floor.doors = BTreeSet::from([door]);
        floor
            .walkable
            .retain(|h| !(103 * 200..104 * 200).contains(h));
        for (home, side) in [(100 * 200 + 97, 100..103), (105 * 200 + 97, 104..106)] {
            let to = floor.beside(door, &BTreeSet::new(), Some(home)).unwrap();
            assert!(side.contains(&(to / 200)), "from {home} he stands on {to}");
            assert!(neighbours(door).any(|n| n == to), "{to}");
        }
        // Another door on his way is no wall, but no place to stand either.
        let second = 101 * 200 + 100;
        floor
            .walkable
            .retain(|h| !(101 * 200..102 * 200).contains(h));
        floor.doors.insert(second);
        let home = Some(100 * 200 + 97);
        let to = floor.beside(door, &BTreeSet::new(), home).unwrap();
        assert_eq!(to / 200, 102, "{to}");
    }
}
