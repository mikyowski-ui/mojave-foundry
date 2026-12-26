//! Ways longer than the engine's route search manages (contracts 14.104).
//!
//! The engine looks for a route with [`SLOTS`] slots, as the original does:
//! on open ground it ends after some 43 steps, in a corridor after about a
//! hundred, and somebody whose way is longer never sets off. This module
//! repeats that search on the map stage's walkable hexes ([`Ground::search`]:
//! the same order, costs and slots) and, for every place a package sends
//! somebody to and every hex he is known to start from, finds the ways the
//! search does not manage. Such a way gets points ([`LongWay::points`]):
//! from each one the search reaches the next with at most [`LEG_SLOTS`]
//! slots, so that a crowd the map stage does not know leaves it room.
//!
//! **What is in the way.** The people of the map where they are placed, the
//! hidden ones not, and locked doors; other doors are open to a person. A
//! place that cannot be reached so is looked for again without the people,
//! then through the locked doors, and in the end the points lead to the hex
//! nearest to it that can be reached.
//!
//! **Who uses them.** The program orders the walk to its goal as ever; only
//! when the engine finds no route (it searches at once, and somebody without
//! one is not busy) does it try the points, the one nearest to the goal
//! first (`codegen::long_ways`). Nothing is remembered: after a talk or a
//! fight he goes on from where he stands.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::sync::OnceLock;

use vault_formats::geometry::HexGrid;

use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{
    ActorRun, Anchor, HexAt, LongWay, PatrolEnd, Place, PlacedKind, Runner, SimId, SimKind,
};

/// The slots of the engine's route search (SPEC-007).
pub const SLOTS: usize = 2_000;

/// A way the search manages with this many slots needs no points.
const ENOUGH_SLOTS: usize = 1_500;

/// The most slots a leg may take, on the ground as the map stage knows it.
pub const LEG_SLOTS: usize = 1_000;

/// Beyond this many steps the search can fail on open ground (measured: 42
/// are found, 45 are not; people in the way shorten it).
pub const SURE_STEPS: u32 = 36;

/// How far from the way's goal somebody may be sent for it to serve him:
/// a person who walks about is not where he was placed.
const PERSON_REACH: u32 = 15;

const HEXES: usize = 40_000;

/// The six neighbours of a hex, itself on the rim: nobody steps off it.
fn neighbours() -> &'static [[u16; 6]] {
    static TABLE: OnceLock<Vec<[u16; 6]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..HEXES as i32)
            .map(|hex| {
                std::array::from_fn(|d| HexGrid::step(hex, d as u8, 1).unwrap_or(hex) as u16)
            })
            .collect()
    })
}

/// The search's estimate from one hex to another, in projected pixels.
fn estimate(from: usize, to: usize) -> i64 {
    let at = |hex: usize| {
        let (h, r) = (199 - (hex % 200) as i64, (hex / 200) as i64);
        (48 * (h / 2) + 32 * (h % 2) + 16 * r, 12 * r - 12 * (h / 2))
    };
    let ((ax, ay), (bx, by)) = (at(from), at(to));
    let (dx, dy) = ((ax - bx).abs(), (ay - by).abs());
    dx + dy - dx.min(dy) / 2
}

fn distance(a: u32, b: u32) -> u32 {
    HexGrid::lattice_distance(a as i32, b as i32).map_or(u32::MAX, |d| d.max(0) as u32)
}

/// One elevation of one map, as somebody walks on it.
#[derive(Debug, Clone)]
pub struct Ground {
    /// Walkable, the doors a person opens included.
    free: Vec<bool>,
    /// Of these, where somebody stands.
    people: BTreeSet<u32>,
    /// Doors that are locked: not walkable.
    locked: BTreeSet<u32>,
    /// Doors of either kind: no place for a point.
    doors: BTreeSet<u32>,
}

/// Who and what is in the way of a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Round {
    /// People and locked doors.
    People,
    /// Locked doors.
    Locks,
    /// Neither.
    Nothing,
}

impl Ground {
    /// Of the walkable hexes, the doors (hex, locked) and the people.
    pub fn new(
        walkable: &[u32],
        doors: impl IntoIterator<Item = (u32, bool)>,
        people: impl IntoIterator<Item = u32>,
    ) -> Self {
        let mut free = vec![false; HEXES];
        for hex in walkable {
            if let Some(cell) = free.get_mut(*hex as usize) {
                *cell = true;
            }
        }
        let (mut locked, mut all) = (BTreeSet::new(), BTreeSet::new());
        for (hex, shut) in doors {
            let Some(cell) = free.get_mut(hex as usize) else {
                continue;
            };
            *cell = !shut;
            all.insert(hex);
            if shut {
                locked.insert(hex);
            }
        }
        Self {
            free,
            people: people.into_iter().collect(),
            locked,
            doors: all,
        }
    }

    fn open(&self, hex: u32, round: Round) -> bool {
        match round {
            Round::People => self.free[hex as usize] && !self.people.contains(&hex),
            Round::Locks => self.free[hex as usize],
            Round::Nothing => self.free[hex as usize] || self.locked.contains(&hex),
        }
    }

    /// The engine's route search with `slots` slots: the steps of the route
    /// it finds, `None` when it finds none. The goal itself may be taken.
    pub fn search(&self, from: u32, to: u32, slots: usize) -> Option<u32> {
        self.search_in(from, to, slots, Round::People)
    }

    fn search_in(&self, from: u32, to: u32, slots: usize, round: Round) -> Option<u32> {
        let near = neighbours();
        let goal = to as usize;
        let mut seen = vec![false; HEXES];
        seen[from as usize] = true;
        // Score, slot, hex, direction, cost, steps: the lowest score is
        // taken, of equal ones the lowest slot.
        let mut front = BinaryHeap::from([Reverse((
            estimate(from as usize, goal),
            0usize,
            from as usize,
            0u8,
            0i64,
            0u32,
        ))]);
        let mut vacant: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
        let (mut unused, mut expanded) = (1usize, 0usize);
        while let Some(Reverse((_, slot, hex, facing, cost, steps))) = front.pop() {
            vacant.push(Reverse(slot));
            if hex == goal {
                return Some(steps);
            }
            expanded += 1;
            if expanded >= slots {
                return None;
            }
            for (d, next) in near[hex].iter().enumerate() {
                let next = usize::from(*next);
                if seen[next] || (next != goal && !self.open(next as u32, round)) {
                    continue;
                }
                if front.len() + 1 >= slots {
                    return None;
                }
                let slot = vacant.pop().map_or_else(
                    || {
                        unused += 1;
                        unused - 1
                    },
                    |Reverse(slot)| slot,
                );
                seen[next] = true;
                let cost = cost + 50 + if d as u8 == facing { 0 } else { 10 };
                front.push(Reverse((
                    estimate(next, goal) + cost,
                    slot,
                    next,
                    d as u8,
                    cost,
                    steps + 1,
                )));
            }
        }
        None
    }

    /// From every hex the next one on the shortest way to `to`, and the
    /// steps left; `None` where no way leads there.
    fn field(&self, to: u32, round: Round) -> Vec<Option<(u32, u32)>> {
        let near = neighbours();
        let mut field = vec![None; HEXES];
        field[to as usize] = Some((to, 0));
        let mut queue = VecDeque::from([to]);
        while let Some(hex) = queue.pop_front() {
            let steps = field[hex as usize].map_or(0, |(_, s)| s);
            for next in near[hex as usize] {
                let next = u32::from(next);
                // Somebody starts where he stands, open or not; from the
                // rim nobody steps.
                if field[next as usize].is_none() && !crate::packages::on_rim(next) {
                    field[next as usize] = Some((hex, steps + 1));
                    if self.open(next, round) {
                        queue.push_back(next);
                    }
                }
            }
        }
        field
    }

    /// The steps of the shortest way, the people not in it; `None` without one.
    pub fn steps(&self, from: u32, to: u32) -> Option<u32> {
        self.field(to, Round::Locks)[from as usize].map(|(_, steps)| steps)
    }

    /// Whether a way of more than [`SURE_STEPS`] steps leads away from `from`.
    pub fn is_wide(&self, from: u32) -> bool {
        self.field(from, Round::Locks)
            .iter()
            .flatten()
            .any(|(_, steps)| *steps > SURE_STEPS)
    }

    /// The hex nearest to `to` that can be reached from `from`.
    fn nearest(&self, from: u32, to: u32) -> u32 {
        let field = self.field(from, Round::Locks);
        (0..HEXES as u32)
            .filter(|h| field[*h as usize].is_some() && self.open(*h, Round::Locks))
            .min_by_key(|h| (distance(*h, to), *h))
            .filter(|h| distance(*h, to) < distance(from, to))
            .unwrap_or(from)
    }

    /// Whether somebody who stands there leaves room to pass.
    fn roomy(&self, hex: u32) -> bool {
        !self.doors.contains(&hex)
            && !self.people.contains(&hex)
            && neighbours()[hex as usize]
                .iter()
                .filter(|n| self.open(u32::from(**n), Round::Locks))
                .count()
                >= 4
    }

    /// The points of the ways to `to` from each of `starts` the search does
    /// not manage, the nearest to `to` (on foot) first; empty when it
    /// manages them all.
    pub fn points(&self, to: u32, starts: &BTreeSet<u32>) -> Vec<u32> {
        let mut points: BTreeMap<u32, u32> = BTreeMap::new();
        for from in starts {
            if self.search(*from, to, ENOUGH_SLOTS).is_some() {
                continue;
            }
            let round = [Round::People, Round::Locks, Round::Nothing]
                .into_iter()
                .find(|round| self.field(to, *round)[*from as usize].is_some());
            // Nothing leads there: as near as he can get.
            let (end, round) = match round {
                Some(round) => (to, round),
                None => (self.nearest(*from, to), Round::Locks),
            };
            if end == *from {
                continue;
            }
            self.leg_points(*from, end, round, &mut points);
            if end != to {
                points.insert(end, 0);
            }
        }
        let mut list: Vec<(u32, u32)> = points.into_iter().map(|(h, steps)| (steps, h)).collect();
        list.sort_unstable();
        list.into_iter().map(|(_, h)| h).collect()
    }

    /// The points between `from` and `end`, with the steps from each to
    /// `end`: laid from the end, each as far out as the search still
    /// reaches the one before it within [`LEG_SLOTS`].
    fn leg_points(&self, from: u32, end: u32, round: Round, points: &mut BTreeMap<u32, u32>) {
        let field = self.field(end, round);
        // From the end to where he stands.
        let mut way = vec![from];
        while let Some((next, _)) = field[way[way.len() - 1] as usize]
            && next != way[way.len() - 1]
        {
            way.push(next);
        }
        way.reverse();
        let last = way.len() - 1;
        let reaches = |i: usize, to: u32| self.search_in(way[i], to, LEG_SLOTS, round).is_some();
        let mut at = 0;
        while !reaches(last, way[at]) {
            // The farthest hex of the way that still reaches this one; the
            // next one always does.
            let (mut near, mut far) = (at + 1, last);
            while far - near > 1 {
                let middle = near.midpoint(far);
                if reaches(middle, way[at]) {
                    near = middle;
                } else {
                    far = middle;
                }
            }
            // A little nearer, when that is a better place to stand.
            let stand = (at + 1..=near)
                .rev()
                .take(10)
                .find(|i| self.roomy(way[*i]))
                .unwrap_or(near);
            at = stand;
            points.entry(way[at]).or_insert(at as u32);
        }
    }
}

/// The ground of every elevation the slice has walkable hexes for.
pub(crate) fn grounds(pass: &Pass<'_>) -> BTreeMap<(String, u8), Ground> {
    let mut doors: BTreeMap<(&str, u8), Vec<(u32, bool)>> = BTreeMap::new();
    let mut people: BTreeMap<(&str, u8), Vec<u32>> = BTreeMap::new();
    for o in pass.placed.values().flatten().filter(|o| !o.marker) {
        let place = (o.map.as_str(), o.elevation);
        match o.kind {
            PlacedKind::Door => doors
                .entry(place)
                .or_default()
                .push((o.hex, o.lock.as_ref().is_some_and(|l| l.locked))),
            PlacedKind::Critter if !o.hidden => people.entry(place).or_default().push(o.hex),
            _ => {}
        }
    }
    pass.slice
        .walkable
        .iter()
        .flat_map(|(map, masks)| masks.iter().map(move |m| (map, m)))
        .map(|(map, mask)| {
            let place = (map.as_str(), mask.elevation);
            let ground = Ground::new(
                &mask.hexes,
                doors.get(&place).into_iter().flatten().copied(),
                people.get(&place).into_iter().flatten().copied(),
            );
            ((map.clone(), mask.elevation), ground)
        })
        .collect()
}

/// What somebody is sent to on one elevation of one map, and from where.
#[derive(Default)]
struct Goals(BTreeMap<(String, u8, u32), (u32, BTreeSet<u32>)>);

impl Goals {
    fn add(&mut self, map: &str, to: HexAt, reach: u32, from: impl IntoIterator<Item = HexAt>) {
        let entry = self
            .0
            .entry((map.to_owned(), to.elevation, to.hex))
            .or_default();
        entry.0 = entry.0.max(reach);
        let from = from
            .into_iter()
            .filter(|f| f.elevation == to.elevation && f.hex != to.hex);
        entry.1.extend(from.map(|f| f.hex));
    }

    /// A chain of points, each reached from the one before it.
    fn chain(&mut self, map: &str, points: &[HexAt], loops_to: Option<usize>) {
        for pair in points.windows(2) {
            self.add(map, pair[1], 0, [pair[0]]);
        }
        if let (Some(last), Some(first)) = (points.last(), loops_to.and_then(|i| points.get(i))) {
            self.add(map, *first, 0, [*last]);
        }
    }
}

/// Where a place is on its map, for somebody placed at `home`.
fn place_hex(pass: &Pass<'_>, place: &Place, home: HexAt) -> Option<(HexAt, u32)> {
    if let Some(first) = place.patrol.first() {
        return Some((*first, 0));
    }
    match &place.anchor {
        Anchor::Hex(at) => Some((*at, 0)),
        Anchor::Editor => Some((home, 0)),
        Anchor::Current | Anchor::Player => None,
        Anchor::Ref(r) => pass
            .placed
            .get(r)?
            .iter()
            .find(|o| o.map == place.map && !o.presence)
            .map(|o| {
                let walks = o.kind == PlacedKind::Critter;
                let at = HexAt {
                    elevation: o.elevation,
                    hex: o.hex,
                };
                (at, if walks { PERSON_REACH } else { 0 })
            }),
    }
}

/// Fills [`ActorRun::ways`] and [`ActorRun::far`], and says so.
pub(crate) fn find(
    pass: &mut Pass<'_>,
    grounds: &BTreeMap<(String, u8), Ground>,
    run: &mut ActorRun,
) {
    let mut goals = Goals::default();
    let references = pass
        .module
        .actors
        .get(&run.base)
        .map(|a| a.placements.clone())
        .unwrap_or_default();
    for reference in &references {
        for o in pass.placed.get(reference).into_iter().flatten() {
            let home = HexAt {
                elevation: o.elevation,
                hex: o.hex,
            };
            run.far |= grounds
                .get(&(o.map.clone(), o.elevation))
                .is_some_and(|g| g.is_wide(o.hex));
            // Where the slots send him here, and where he comes in or goes
            // out when he is on several maps.
            let mut to: Vec<(HexAt, u32)> = Vec::new();
            let mut from = vec![home];
            for (i, slot) in run.slots.iter().enumerate() {
                let own = slot.own.iter().find(|o| o.references.contains(reference));
                for place in own.map_or(&slot.places, |o| &o.places) {
                    if place.map != o.map {
                        continue;
                    }
                    let reach = if slot.runner == Runner::Sandbox {
                        place.radius
                    } else {
                        0
                    };
                    to.extend(place_hex(pass, place, home).map(|(at, r)| (at, r.max(reach))));
                    from.extend(place.arrive);
                    let around =
                        (place.patrol_end == PatrolEnd::Loop).then_some(place.patrol_loop as usize);
                    goals.chain(&o.map, &place.patrol, around);
                }
                for (n, leg) in slot.legs.iter().enumerate() {
                    if leg.map == o.map {
                        to.extend(leg.points.first().map(|at| (*at, 0)));
                        let around =
                            (slot.legs.len() == 1 && slot.legs_loop == Some(n as u32)).then_some(0);
                        goals.chain(&o.map, &leg.points, around);
                    }
                }
                let rows = run
                    .references
                    .iter()
                    .find(|r| r.reference == *reference)
                    .and_then(|r| r.slots.get(i))
                    .unwrap_or(&slot.presence);
                for row in rows.iter().filter(|row| row.map == o.map) {
                    to.extend(row.door.map(|at| (at, 0)));
                    from.extend(row.enter.into_iter().chain(row.arrive));
                    from.extend(row.ways_in.iter().map(|way| way.at));
                }
            }
            from.extend(to.iter().map(|(at, _)| *at));
            for (at, reach) in to {
                goals.add(&o.map, at, reach, from.iter().copied());
            }
        }
    }
    let ways = goals
        .0
        .into_iter()
        .filter_map(|((map, elevation, goal), (reach, starts))| {
            let points = grounds
                .get(&(map.clone(), elevation))?
                .points(goal, &starts);
            (!points.is_empty()).then_some(LongWay {
                map,
                elevation,
                goal,
                reach,
                points,
            })
        });
    run.ways = ways.collect();
    // The one that is meant before one whose surroundings it lies in.
    run.ways.sort_by(|a, b| {
        (&a.map, a.elevation, a.reach, a.goal).cmp(&(&b.map, b.elevation, b.reach, b.goal))
    });
    for way in &run.ways {
        let (points, left) = (way.points.len(), distance(way.points[0], way.goal));
        let near = grounds
            .get(&(way.map.clone(), way.elevation))
            .is_none_or(|g| g.search(way.points[0], way.goal, SLOTS).is_some());
        let what = if near {
            format!(
                "the way to hex {} on map {} goes by {points} points",
                way.goal, way.map
            )
        } else {
            format!(
                "nothing leads to hex {} on map {}: the way ends {left} hexes before it",
                way.goal, way.map
            )
        };
        pass.diag(
            Diag::note(Category::LongWay, what)
                .owned_by(&SimId::of(SimKind::Actor, &run.base))
                .about(way.map.clone()),
        );
    }
}
