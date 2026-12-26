//! Ground the edge of a map's window cuts off (contracts 14.138).
//!
//! An exterior map is a window of its worldspace. Ground on it that is
//! joined to the rest only by a way round outside the window is an island
//! here: a door on it leads there and back, and nobody ever comes to it, nor
//! to what lies behind the door. The world map gets an entrance behind the
//! door ([`WorldRules::beyond`] says whether the source has the way round):
//! the ground itself lies at the edge of the map, mostly beyond the view
//! border, where the engine puts nobody. The door out leads to the world map
//! then, never back onto the ground. Ground that holds more than its door gets
//! no entrance: that would be lost.
//!
//! Ground is **cut off** when
//!
//! - it is on an exterior map and holds the exit of one door into a map of
//!   the layer, and no other exit (door, stair, seam, world map);
//! - no way leads onto it but that door's way back;
//! - no start reaches it. The starts are every ground the world map or a
//!   script puts somebody on ([`WorldRules::starts`]) and every ground with
//!   an exit to the world map; from there the exits of the whole layer are
//!   followed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::Role;
use crate::arrival_exits::{Ground, LandingRule, WorldLanding};
use crate::islands::{Components, components};
use crate::plan::{MapPlan, PlannedTown};
use crate::walk::neighbours;

/// Places of a map (by its index): elevation and hex.
pub type StartRule<'a> = dyn Fn(usize, &Ground) -> Vec<(usize, i32)> + 'a;

/// What the caller of a whole-world layer knows of the world.
#[derive(Clone, Copy)]
pub struct WorldRules<'a> {
    /// Where the world map puts the player down on a map.
    pub landing: &'a LandingRule<'a>,
    /// Where on a map somebody stands who came by no exit.
    pub starts: &'a StartRule<'a>,
    /// Whether the source leads from cut-off ground round outside the window
    /// to ground that is reached, and its door is open.
    pub beyond: &'a dyn Fn(&CutOff, &Reached) -> Beyond,
}

/// Cut-off ground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutOff {
    /// The map's index, and the elevation.
    pub map: usize,
    pub elevation: usize,
    pub hexes: BTreeSet<i32>,
    /// Its one door, and where that puts somebody down: map, elevation, hex.
    pub door: String,
    pub inside: (usize, usize, i32),
    /// Where the door's partner puts somebody down here, if it leads here.
    pub arrival: Option<i32>,
}

/// What the source has beyond the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Beyond {
    /// A way outside the window to ground that is reached, and a door that
    /// is open: an entrance.
    Leads,
    /// No entrance, and why.
    No(String),
}

/// Cut-off ground in a built map: an entrance the world map gets onto it
/// (for the city table), or why it gets none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutOffReport {
    pub door: String,
    pub elevation: u8,
    /// Where the entrance puts somebody down, behind the door: the map's
    /// number, elevation and hex.
    pub inside: (u32, u8, i32),
    /// How many hexes the ground has.
    pub size: usize,
    /// Why there is no entrance.
    pub refused: Option<String>,
}

/// The parts of the ground of every map, by map and elevation.
type Parts = Vec<Vec<Components>>;

/// A part of the ground: map, elevation, number.
type Part = (usize, usize, usize);

/// The ground a start reaches.
pub struct Reached {
    parts: Parts,
    reached: BTreeSet<Part>,
}

impl Reached {
    /// Whether `hex` of a map (by its index) is ground a start reaches, on
    /// any elevation.
    pub fn holds(&self, map: usize, hex: i32) -> bool {
        self.parts.get(map).is_some_and(|elevations| {
            elevations.iter().enumerate().any(|(e, parts)| {
                parts
                    .of(hex)
                    .is_some_and(|part| self.reached.contains(&(map, e, part)))
            })
        })
    }
}

/// The exit grids of one door, stair, seam or way to the world map.
#[derive(Debug, Clone, Default)]
struct Way {
    map: usize,
    elevation: usize,
    grid: Vec<i32>,
    from: String,
    /// A door between two maps.
    door: bool,
    /// Map, elevation, hex; `None`: to the world map or a stub.
    to: Option<(usize, usize, i32)>,
}

/// The parts a way's grids lie in or beside.
fn sides(parts: &Parts, way: &Way) -> BTreeSet<Part> {
    let here = &parts[way.map][way.elevation];
    way.grid
        .iter()
        .filter_map(|h| here.around(*h))
        .map(|part| (way.map, way.elevation, part))
        .collect()
}

/// The part somebody stands in who comes by `way`.
fn arrives(parts: &Parts, way: &Way) -> Option<Part> {
    let (map, elevation, hex) = way.to?;
    let part = parts.get(map)?.get(elevation)?.around(hex)?;
    Some((map, elevation, part))
}

/// The ground `starts` reach, and the cut-off ground of the maps `exterior`
/// names, by map, elevation and first hex.
fn cut_off(
    parts: Parts,
    ways: &[Way],
    starts: &BTreeSet<Part>,
    exterior: &dyn Fn(usize) -> bool,
) -> (Reached, Vec<CutOff>) {
    let mut out_of: BTreeMap<Part, Vec<&Way>> = BTreeMap::new();
    let mut into: BTreeMap<Part, Vec<&Way>> = BTreeMap::new();
    for way in ways {
        for part in sides(&parts, way) {
            out_of.entry(part).or_default().push(way);
        }
        if let Some(part) = arrives(&parts, way) {
            into.entry(part).or_default().push(way);
        }
    }
    let mut reached = starts.clone();
    // An exit to the world map is a way in as well: who left by it is put
    // down beside it when he comes back.
    reached.extend(
        out_of
            .iter()
            .filter(|(_, ways)| ways.iter().any(|w| w.to.is_none()))
            .map(|(part, _)| *part),
    );
    let mut queue: VecDeque<Part> = reached.iter().copied().collect();
    while let Some(part) = queue.pop_front() {
        for way in out_of.get(&part).into_iter().flatten() {
            if let Some(next) = arrives(&parts, way)
                && reached.insert(next)
            {
                queue.push_back(next);
            }
        }
    }
    let mut found = Vec::new();
    for (part, ways) in &out_of {
        let (map, elevation, number) = *part;
        let [door] = ways.as_slice() else {
            continue;
        };
        let Some(inside) = door.to.filter(|_| door.door) else {
            continue;
        };
        let behind = arrives(&parts, door);
        if reached.contains(part)
            || !exterior(map)
            || exterior(inside.0)
            || behind.is_none_or(|part| reached.contains(&part))
        {
            continue;
        }
        let arrival = match into.get(part).map(Vec::as_slice) {
            // The door's way back leads to other ground.
            None | Some([]) => None,
            Some([back]) if back.door && back.map == inside.0 => back.to.map(|to| to.2),
            Some(_) => continue,
        };
        found.push(CutOff {
            map,
            elevation,
            hexes: parts[map][elevation].members(number).collect(),
            door: door.from.clone(),
            inside,
            arrival,
        });
    }
    (Reached { parts, reached }, found)
}

/// Every exit of the layer.
fn ways(plans: &[MapPlan]) -> Vec<Way> {
    let mut out = Vec::new();
    for (map, plan) in plans.iter().enumerate() {
        for (elevation, e) in plan.elevations.iter().enumerate() {
            let way = |grid: &[i32], from: &str| Way {
                map,
                elevation,
                grid: grid.to_vec(),
                from: from.to_owned(),
                ..Way::default()
            };
            out.extend(e.door_exits.iter().map(|x| way(&x.grid_hexes, &x.door)));
            out.extend(e.town_exits.iter().map(|t| way(&t.grid, &t.from)));
            out.extend(e.links.iter().map(|l| Way {
                door: l.kind == crate::LinkKind::Door,
                to: Some((l.to.0, usize::from(l.to.1), l.to.2)),
                ..way(&l.grid, &l.from)
            }));
        }
    }
    out
}

/// Gives every cut-off ground of a whole-world layer the source leads to an
/// entrance on the world map and a way out beside it, and reports each on its
/// map. `landed`: where the world map lands already, by map.
pub(crate) fn plan_entrances(
    plans: &mut [MapPlan],
    rules: &WorldRules,
    landed: &[Vec<WorldLanding>],
) {
    let parts: Parts = plans
        .iter()
        .map(|plan| {
            let storeys = plan.elevations.iter();
            storeys
                .map(|e| components(|h| e.walkable[h as usize]))
                .collect()
        })
        .collect();
    let mut starts = BTreeSet::new();
    for (m, plan) in plans.iter().enumerate() {
        let Some(ground) = crate::arrival_exits::ground(plan) else {
            continue;
        };
        let landings = landed[m].iter().map(|l| (usize::from(l.elevation), l.hex));
        for (e, hex) in (rules.starts)(m, &ground).into_iter().chain(landings) {
            let part = parts[m].get(e).and_then(|parts| parts.around(hex));
            starts.extend(part.map(|part| (m, e, part)));
        }
    }
    let exterior = |m: usize| plans[m].whole_world_exterior();
    let (reached, found) = cut_off(parts, &ways(plans), &starts, &exterior);
    for cut in found {
        let more = things_on(&plans[cut.map], &cut);
        let refused = match (rules.beyond)(&cut, &reached) {
            Beyond::No(why) => Some(why),
            Beyond::Leads if !more.is_empty() => {
                let more: Vec<String> = more.into_iter().collect();
                Some(format!("the ground holds more: {}", more.join(", ")))
            }
            Beyond::Leads if !crate::plan::inside_view_border(cut.inside.2) => {
                Some("the place behind its door lies beyond the view border".to_owned())
            }
            Beyond::Leads => {
                if let Some(hex) = cut.arrival {
                    out_to_the_world(plans, &cut, hex);
                }
                None
            }
        };
        let (behind, elevation, hex) = cut.inside;
        plans[cut.map].cut_off.push(CutOffReport {
            size: cut.hexes.len(),
            door: cut.door,
            elevation: cut.elevation as u8,
            inside: (plans[behind].number, elevation as u8, hex),
            refused,
        });
    }
}

/// What but its door the ground holds, on it or beside it: things to be used
/// or taken, and people.
fn things_on(plan: &MapPlan, cut: &CutOff) -> BTreeSet<String> {
    let elevation = &plan.elevations[cut.elevation];
    let on = |hex: i32| {
        cut.hexes.contains(&hex) || neighbours(hex).any(|beside| cut.hexes.contains(&beside))
    };
    let usable = &plan.input.options.interactive;
    let things = elevation
        .placements
        .iter()
        .filter(|p| p.role == Role::Door || crate::plan::interactive_placement(p, usable))
        .filter(|p| p.reference != cut.door && on(p.hex))
        .map(|p| p.reference.clone());
    // Who stands beyond the window (`crate::edge`) is put only where somebody
    // arrives, so never here once the door leads to the world map.
    let edge = &plan.input.options.edge_people;
    let people = plan.input.critters.iter().enumerate();
    let people = people
        .filter(|(_, c)| edge.iter().all(|p| p.reference != c.reference))
        .filter(|(i, c)| plan.critter_elevation[*i] == cut.elevation && !c.hidden)
        .filter(|(_, c)| {
            let [x, y] = c.position.map(f64::from);
            plan.frame.hex_of_source(x, y).is_some_and(on)
        })
        .map(|(_, c)| c.reference.clone());
    things.chain(people).collect()
}

/// The door that leads out onto the ground, on `hex`, leads to the world map
/// instead: nobody comes from the ground to anything.
fn out_to_the_world(plans: &mut [MapPlan], cut: &CutOff, hex: i32) {
    let to = (cut.map, cut.elevation as u8, hex);
    for elevation in &mut plans[cut.inside.0].elevations {
        let links = std::mem::take(&mut elevation.links);
        for link in links {
            if link.kind != crate::LinkKind::Door || (link.to.0, link.to.1, link.to.2) != to {
                elevation.links.push(link);
                continue;
            }
            elevation.town_exits.push(PlannedTown {
                kind: crate::hub::TownExitKind::Door,
                from: link.from,
                door_hex: link.door_hex,
                grid: link.grid,
                world: false,
            });
        }
    }
    let ground = &mut plans[cut.map].elevations[cut.elevation];
    ground.arrivals.retain(|(at, _)| *at != hex);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(column: i32, row: i32) -> i32 {
        row * 200 + column
    }

    /// Ground on the columns `from` to `to` of the rows 60 to 70.
    fn field(spans: &[(i32, i32)]) -> Components {
        let on = |h: i32| {
            (60..=70).contains(&(h / 200))
                && spans.iter().any(|(a, b)| (*a..=*b).contains(&(h % 200)))
        };
        components(on)
    }

    fn door(name: &str, map: usize, grid: i32, to: (usize, usize, i32)) -> Way {
        Way {
            map,
            grid: vec![grid],
            from: name.to_owned(),
            door: true,
            to: Some(to),
            ..Way::default()
        }
    }

    /// Map 0: the open country (columns 20 to 60) and an island (100 to
    /// 110); map 1: a cave behind the island's door; map 2: a house.
    fn world() -> (Parts, Vec<Way>, BTreeSet<Part>) {
        let parts = vec![
            vec![field(&[(20, 60), (100, 110)])],
            vec![field(&[(50, 80)])],
            vec![field(&[(50, 80)])],
        ];
        let ways = vec![
            door("cave", 0, hex(105, 60), (1, 0, hex(60, 65))),
            door("out", 1, hex(50, 65), (0, 0, hex(105, 62))),
            door("house", 0, hex(30, 60), (2, 0, hex(60, 65))),
            door("back", 2, hex(50, 65), (0, 0, hex(30, 62))),
        ];
        let start = parts[0][0].of(hex(40, 65)).unwrap();
        (parts, ways, BTreeSet::from([(0, 0, start)]))
    }

    fn found(parts: Parts, ways: &[Way], starts: &BTreeSet<Part>) -> Vec<CutOff> {
        cut_off(parts, ways, starts, &|m| m == 0).1
    }

    #[test]
    fn ground_only_its_own_door_leads_to_is_cut_off() {
        let (parts, ways, starts) = world();
        let (reached, cut) = cut_off(parts, &ways, &starts, &|m| m == 0);
        let [one] = cut.as_slice() else {
            panic!("{cut:?}");
        };
        assert_eq!((one.map, one.elevation, one.door.as_str()), (0, 0, "cave"));
        assert_eq!(one.inside, (1, 0, hex(60, 65)));
        assert_eq!(one.arrival, Some(hex(105, 62)));
        assert_eq!(one.hexes.len(), 11 * 11);
        assert!(reached.holds(0, hex(40, 65)) && reached.holds(2, hex(60, 65)));
        assert!(!reached.holds(0, hex(105, 65)) && !reached.holds(1, hex(60, 65)));
    }

    #[test]
    fn ground_with_another_way_in_or_out_is_not() {
        // The cave has a second mouth in the open country.
        let (parts, mut ways, starts) = world();
        ways.push(door("mouth", 0, hex(50, 60), (1, 0, hex(70, 65))));
        assert!(found(parts, &ways, &starts).is_empty());
        // A second door on the island.
        let (parts, mut ways, starts) = world();
        ways.push(door("shed", 0, hex(108, 60), (1, 0, hex(70, 65))));
        assert!(found(parts, &ways, &starts).is_empty());
        // Somebody else comes onto it.
        let (parts, mut ways, starts) = world();
        ways.push(door("slide", 1, hex(80, 65), (0, 0, hex(107, 62))));
        assert!(found(parts, &ways, &starts).is_empty());
        // A way to the world map.
        let (parts, mut ways, starts) = world();
        ways.push(Way {
            grid: vec![hex(110, 65)],
            ..Way::default()
        });
        assert!(found(parts, &ways, &starts).is_empty());
        // A script puts somebody there, or into the cave.
        for at in [(0, hex(105, 65)), (1, hex(60, 65))] {
            let (parts, ways, mut starts) = world();
            let part = parts[at.0][0].of(at.1).unwrap();
            starts.insert((at.0, 0, part));
            assert!(found(parts, &ways, &starts).is_empty(), "{at:?}");
        }
    }

    #[test]
    fn a_way_back_to_other_ground_stays_and_ground_indoors_is_none() {
        // The door inside leads to the open country: nobody gets in either.
        let (parts, mut ways, starts) = world();
        ways[1].to = Some((0, 0, hex(40, 62)));
        let cut = found(parts, &ways, &starts);
        assert!(
            matches!(&cut[..], [one] if one.arrival.is_none()),
            "{cut:?}"
        );
        let (parts, ways, starts) = world();
        assert!(cut_off(parts, &ways, &starts, &|_| false).1.is_empty());
    }
}
