//! A way out beside the place the world map puts the player down on
//! (contracts 14.129).
//!
//! The town-map exit of a whole-world map stands beside the map's own
//! entrance (`links::world_exit`), but who travels there over the world map
//! lands where his marker says (14.57), sometimes hundreds of steps away or
//! on another storey. Once everything stands where it stays, a landing with
//! no such exit within [`FAR`] steps on its own storey gets a second one.

use std::collections::BTreeSet;

use vault_formats::HexGrid;

use crate::islands::on_border;
use crate::plan::{MapPlan, PlannedTown, inside_view_border};
use crate::walk::{HEXES, neighbours};
use crate::{route, ways};

/// A way out farther than this many steps on foot is far: two screens of 640
/// side by side, 32 pixels a step.
pub const FAR: i32 = 40;
/// How many steps from the landing the exit may stand: off the hexes his
/// companions take, and within a screen.
pub const BESIDE: std::ops::RangeInclusive<i32> = 6..=20;
/// The most hexes it has.
const GRID: usize = 3;

/// The ground of a built map, or of one about to be written.
pub struct Ground {
    /// Per elevation, the hexes somebody can walk on.
    pub walkable: Vec<Vec<bool>>,
    /// The exit grids of doors: elevation and hex.
    pub grids: BTreeSet<(usize, i32)>,
    /// The map's own entrance.
    pub entry: (usize, i32),
    /// The references that are objects here.
    pub placed: BTreeSet<String>,
}

/// Where the world map puts the player down on a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldLanding {
    pub elevation: u8,
    pub hex: i32,
    /// The hexes of that elevation in trigger volumes: no exit stands there,
    /// for the way to it would set them off.
    pub triggers: BTreeSet<i32>,
}

/// Where the world map lands on a map (by its index), given its ground: a map
/// of several areas has several landings.
pub type LandingRule<'a> = dyn Fn(usize, &Ground) -> Vec<WorldLanding> + 'a;

/// An elevation as [`place`] looks at it.
pub struct Storey<'a> {
    pub walkable: &'a [bool],
    /// The hexes of every exit grid, one list an exit.
    pub exits: &'a [Vec<i32>],
    /// The hexes of the exits to the town or world map.
    pub out: &'a BTreeSet<i32>,
    /// What can be used, taken or spoken to.
    pub things: &'a BTreeSet<i32>,
    /// Where ways to these begin, and where somebody arrives.
    pub starts: &'a BTreeSet<i32>,
    pub arrivals: &'a BTreeSet<i32>,
    /// Where nothing may be put.
    pub held: &'a BTreeSet<i32>,
}

/// What [`place`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A way out is near enough: this many steps.
    Near(i32),
    /// The way out is this far, or there is none on the storey; the exit goes
    /// on these hexes (none: no place for one).
    Far(Option<i32>, Vec<i32>),
}

/// Steps on foot from `from` to every hex, over the ground: an exit grid is
/// reached and not crossed.
fn steps(from: i32, storey: &Storey) -> Vec<i32> {
    let grids: BTreeSet<i32> = storey.exits.iter().flatten().copied().collect();
    let mut steps = vec![-1; HEXES];
    steps[from as usize] = 0;
    let mut queue = std::collections::VecDeque::from([from]);
    while let Some(at) = queue.pop_front() {
        if grids.contains(&at) {
            continue;
        }
        for next in neighbours(at) {
            if steps[next as usize] < 0 && (storey.walkable[next as usize] || grids.contains(&next))
            {
                steps[next as usize] = steps[at as usize] + 1;
                queue.push_back(next);
            }
        }
    }
    steps
}

/// Where the exit of a landing on `landing` goes: the nearest hexes within
/// [`BESIDE`] steps, joined to the landing, inside the view border, held by
/// nothing, beside no arrival and no thing, that no way to another thing runs over
/// (contracts 14.110; the ways from the landing count to things out of view
/// too) and that part no ground.
#[must_use]
pub fn place(landing: i32, storey: &Storey) -> Found {
    let steps = steps(landing, storey);
    let out = storey.out.iter().map(|h| steps[*h as usize]);
    let nearest = out.filter(|s| *s >= 0).min();
    if let Some(near) = nearest.filter(|s| *s <= FAR) {
        return Found::Near(near);
    }
    let free = |h: i32| storey.walkable[h as usize];
    let mut crossed: BTreeSet<i32> = BTreeSet::new();
    for goal in storey.things {
        let from = storey.starts.iter().copied();
        for from in from
            .filter(|from| *from != landing && route::in_view(*from, *goal))
            .chain([landing])
        {
            crossed.extend(route::walk_to(from, *goal, free).into_iter().flatten());
        }
    }
    let mut keep = storey.arrivals.clone();
    keep.insert(landing);
    // Nor beside a thing: whoever goes there steps on what is next to it.
    let near = keep.iter().chain(storey.things);
    let beside: BTreeSet<i32> = near.flat_map(|a| neighbours(*a)).collect();
    let may = |h: i32| {
        BESIDE.contains(&steps[h as usize])
            && HexGrid::lattice_distance(landing, h).is_ok_and(|d| d >= *BESIDE.start())
            && free(h)
            && !on_border(h)
            && inside_view_border(h)
            && !crossed.contains(&h)
            && !keep.contains(&h)
            && !beside.contains(&h)
            && !storey.held.contains(&h)
            && !storey.exits.iter().any(|grid| grid.contains(&h))
    };
    let others: Vec<&[i32]> = storey.exits.iter().map(Vec::as_slice).collect();
    let whole = |grid: &[i32]| !ways::parts(storey.walkable, grid, &others, &keep);
    let mut places: Vec<i32> = (0..HEXES as i32).filter(|h| may(*h)).collect();
    places.sort_by_key(|h| (steps[*h as usize], *h));
    let mut best: Vec<i32> = Vec::new();
    for hex in places {
        if !whole(&[hex]) {
            continue;
        }
        let mut grid = vec![hex];
        for next in neighbours(hex).filter(|h| may(*h)) {
            grid.push(next);
            if !whole(&grid) {
                grid.pop();
            }
            if grid.len() == GRID {
                break;
            }
        }
        if grid.len() > best.len() {
            best = grid;
        }
        if best.len() == GRID {
            break;
        }
    }
    best.sort_unstable();
    Found::Far(nearest, best)
}

/// The [`Ground`] of a map about to be written.
pub(crate) fn ground(plan: &MapPlan) -> Option<Ground> {
    let mut grids = BTreeSet::new();
    let mut placed = BTreeSet::new();
    for (e, elevation) in plan.elevations.iter().enumerate() {
        let doors = elevation.door_exits.iter().flat_map(|x| &x.grid_hexes);
        let links = elevation.links.iter();
        let links = links.filter(|l| l.kind == crate::LinkKind::Door);
        let all = doors.chain(links.flat_map(|l| &l.grid));
        grids.extend(all.map(|hex| (e, *hex)));
        let objects = elevation.placements.iter();
        let objects = objects.chain(&elevation.hidden_placements);
        placed.extend(objects.map(|p| p.reference.clone()));
    }
    Some(Ground {
        walkable: plan.elevations.iter().map(|e| e.walkable.clone()).collect(),
        grids,
        entry: (plan.entrance_elevation, plan.entrance_hex()?),
        placed,
    })
}

/// Gives a whole-world map (index `m`) an exit beside each place `rule` lands
/// on that is far from those there are, and notes it on the map. One put down
/// for an area counts for the next. The landings.
pub(crate) fn plan_exits(plan: &mut MapPlan, m: usize, rule: &LandingRule) -> Vec<WorldLanding> {
    let Some(ground) = ground(plan) else {
        return Vec::new();
    };
    let landings = rule(m, &ground);
    if plan.input.options.world_exit_barred {
        return landings;
    }
    for landing in &landings {
        // Never beside where another area lands either.
        let others = landings.iter().filter(|l| l.elevation == landing.elevation);
        plan_exit(plan, landing, &others.map(|l| l.hex).collect());
    }
    landings
}

/// The exit of one landing; `landings` are all of its storey.
fn plan_exit(plan: &mut MapPlan, landing: &WorldLanding, landings: &BTreeSet<i32>) {
    let e = usize::from(landing.elevation);
    let Some(elevation) = plan.elevations.get(e) else {
        return;
    };
    let mut around = ways::around(plan, e);
    around.arrivals.extend(landings);
    around.starts.extend(landings);
    let mut exits: Vec<Vec<i32>> = Vec::new();
    exits.extend(elevation.door_exits.iter().map(|x| x.grid_hexes.clone()));
    exits.extend(elevation.links.iter().map(|l| l.grid.clone()));
    exits.extend(elevation.town_exits.iter().map(|t| t.grid.clone()));
    let out = elevation.town_exits.iter().flat_map(|t| t.grid.clone());
    let things: BTreeSet<i32> = around.things.iter().map(|t| t.0).collect();
    let mut held: BTreeSet<i32> = landing.triggers.clone();
    held.extend(elevation.placements.iter().map(|p| p.hex));
    held.extend(elevation.hidden_placements.iter().map(|p| p.hex));
    held.extend(&elevation.door_hexes);
    held.extend(&elevation.ways);
    held.extend(&things);
    let found = place(
        landing.hex,
        &Storey {
            walkable: &elevation.walkable,
            exits: &exits,
            out: &out.collect(),
            things: &things,
            starts: &around.starts,
            arrivals: &around.arrivals,
            held: &held,
        },
    );
    let Found::Far(steps, grid) = found else {
        return;
    };
    let far = steps.map_or_else(
        || "no way to the town map on its storey".to_owned(),
        |steps| format!("{steps} steps from the nearest way to the town map"),
    );
    let what = if grid.is_empty() {
        format!("no place for one within {} steps", BESIDE.end())
    } else {
        let hexes: Vec<String> = grid.iter().map(i32::to_string).collect();
        format!("one put on {}", hexes.join(", "))
    };
    plan.notes.push(format!(
        "the world map lands on hex {} of elevation {e}, {far}: {what}",
        landing.hex
    ));
    if !grid.is_empty() {
        plan.elevations[e].town_exits.push(PlannedTown {
            kind: crate::hub::TownExitKind::Door,
            from: "world map exit beside the arrival".to_owned(),
            door_hex: None,
            grid,
            world: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(column: i32, row: i32) -> i32 {
        row * 200 + column
    }

    /// An open field with a landing on (100, 60) and the way out at `out`.
    struct Field {
        walkable: Vec<bool>,
        exits: Vec<Vec<i32>>,
        things: BTreeSet<i32>,
        held: BTreeSet<i32>,
    }

    const LANDING: i32 = 60 * 200 + 100;

    impl Field {
        fn new(out: Option<i32>) -> Self {
            Field {
                walkable: vec![true; HEXES],
                exits: out.into_iter().map(|h| vec![h]).collect(),
                things: BTreeSet::new(),
                held: BTreeSet::new(),
            }
        }

        fn found(&self) -> Found {
            place(
                LANDING,
                &Storey {
                    walkable: &self.walkable,
                    exits: &self.exits,
                    out: &self.exits.iter().flatten().copied().collect(),
                    things: &self.things,
                    starts: &BTreeSet::new(),
                    arrivals: &BTreeSet::new(),
                    held: &self.held,
                },
            )
        }

        fn grid(&self) -> Vec<i32> {
            match self.found() {
                Found::Far(_, grid) => grid,
                near => panic!("{near:?}"),
            }
        }
    }

    #[test]
    fn only_a_far_way_out_gets_a_second_one() {
        assert_eq!(Field::new(Some(hex(100, 100))).found(), Found::Near(40));
        let Found::Far(Some(41), grid) = Field::new(Some(hex(100, 101))).found() else {
            panic!("41 steps are far");
        };
        assert_eq!(grid.len(), 3);
        for h in &grid {
            let far = HexGrid::lattice_distance(LANDING, *h).unwrap();
            assert!(BESIDE.contains(&far), "{h} is {far} steps from the landing");
        }
        assert!(matches!(Field::new(None).found(), Found::Far(None, g) if g.len() == 3));
        // One behind a wall is none.
        let mut walled = Field::new(Some(hex(100, 80)));
        for column in 0..200 {
            walled.walkable[hex(column, 70) as usize] = false;
        }
        let Found::Far(None, grid) = walled.found() else {
            panic!("nobody gets there");
        };
        assert!(!grid.is_empty() && grid.iter().all(|h| h / 200 < 70));
    }

    #[test]
    fn it_keeps_off_triggers_things_and_the_ways_to_them() {
        let mut field = Field::new(None);
        let first = field.grid();
        field.held.extend(&first);
        let second = field.grid();
        assert!(second.iter().all(|h| !first.contains(h)));
        // Whoever goes from the landing to a thing does not leave the map.
        let mut field = Field::new(None);
        let goal = neighbours(first[0])
            .find(|h| HexGrid::lattice_distance(LANDING, *h).unwrap() > 6)
            .unwrap();
        field.things.insert(goal);
        let grid = field.grid();
        let way = route::walk_to(LANDING, goal, |_| true).unwrap();
        assert_eq!(grid.len(), 3);
        assert!(grid.iter().all(|h| !way.contains(h) && *h != goal));
        assert!(neighbours(goal).all(|h| !grid.contains(&h)));
        // Every place taken: none, and it says so.
        let mut field = Field::new(None);
        field.held.extend(0..HEXES as i32);
        assert_eq!(field.found(), Found::Far(None, Vec::new()));
    }

    #[test]
    fn it_never_closes_a_corridor() {
        // A corridor one hex wide: any exit in it would part the ground.
        let mut field = Field::new(None);
        field.walkable = vec![false; HEXES];
        for row in 30..150 {
            field.walkable[hex(100, row) as usize] = true;
        }
        assert_eq!(field.found(), Found::Far(None, Vec::new()));
    }
}
