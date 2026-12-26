//! The way round outside a map's window (contracts 14.138): whether the
//! source leads from ground the window cuts off
//! ([`map_builder::cut_off`]) to ground of the world that is reached.
//!
//! The way is looked for on the source's navigation meshes, over the links
//! their triangles have, those into the mesh of the next cell included. It
//! has to leave the window: ground that is joined inside it, and still in two
//! parts on the map, is shut by something on the map (a slope, a thing), and
//! an entrance would only hide that. It ends on a triangle whose middle is
//! reached ground on some map of the same worldspace.
//!
//! What closes a way ([`crate::closers`]) closes this one too, and so does a
//! locked door out there: ground that is reached only past such a thing gets
//! no entrance, and the thing is named.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use map_builder::closers::{HEAD, KNEE};
use mir::{CellDoc, NavmeshDoc};

use crate::ConvertError;

/// How far (source units) from a hex's centre a triangle counts as under it:
/// as the builder takes the navmesh.
const UNDER: f64 = 24.0;

/// A triangle: its mesh's place in [`Meshes::list`], and its number.
type At = (usize, usize);

/// Where a cell is in its worldspace.
type Cell = (i32, i32);

/// The size of an exterior cell, source units.
const CELL: f64 = 4096.0;

/// Something that closes a way out there: its name and its body.
#[derive(Debug, Clone)]
pub(super) struct Shut {
    pub name: String,
    pub body: Vec<[[f32; 3]; 3]>,
}

/// The cells of a worldspace, read when a way comes to them.
pub(super) trait Country {
    fn cell(&self, x: i32, y: i32) -> Result<Option<CellDoc>, ConvertError>;
    /// What closes a way in a cell at the start.
    fn shut(&self, cell: &CellDoc) -> Result<Vec<Shut>, ConvertError>;
}

/// A worldspace of the extracted data.
pub(super) struct Worldspace<'a> {
    pub mir: &'a mir::Mir,
    pub name: &'a str,
}

impl Country for Worldspace<'_> {
    fn cell(&self, x: i32, y: i32) -> Result<Option<CellDoc>, ConvertError> {
        self.mir.cell(self.name, x, y).map_err(crate::map::stage)
    }

    fn shut(&self, cell: &CellDoc) -> Result<Vec<Shut>, ConvertError> {
        let records = self.mir.records().ok();
        let members =
            crate::map::group_members_with_records(cell.references.iter(), records.as_ref());
        let things = crate::closers::of(self.mir, &cell.references, &members, &BTreeSet::new())?;
        let doors = crate::closers::locked_doors(self.mir, &cell.references);
        Ok(things
            .into_iter()
            .map(|(name, closer)| (name, closer.body))
            .chain(doors)
            .map(|(name, body)| Shut { name, body })
            .collect())
    }
}

/// What the way leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Way {
    /// Joined inside the window.
    Inside,
    /// Round outside to reached ground, over this many triangles.
    Round(usize),
    /// Only past these.
    Past(BTreeSet<String>),
    /// Nowhere that is reached.
    Nowhere,
    /// No navmesh lies under the ground.
    NoMesh,
}

/// A mesh with the things that shut its triangles.
struct Mesh {
    doc: NavmeshDoc,
    shut: BTreeMap<usize, BTreeSet<String>>,
}

/// The meshes read so far.
struct Meshes<'a> {
    country: &'a dyn Country,
    read: BTreeSet<Cell>,
    list: Vec<Mesh>,
    by_form: BTreeMap<String, usize>,
}

fn middle(corners: &[[f32; 3]; 3]) -> [f64; 2] {
    [0, 1].map(|c| corners.iter().map(|p| f64::from(p[c])).sum::<f64>() / 3.0)
}

/// The cell a source point lies in.
fn cell_at(p: [f64; 2]) -> Cell {
    let [x, y] = p.map(|c| (c / CELL).floor() as i32);
    (x, y)
}

/// Whether two triangles overlap, seen from above.
fn overlap(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> bool {
    // Apart when some edge of either has the other wholly outside it.
    let apart = |a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]| {
        (0..3).any(|i| {
            let (p, q, r) = (a[i], a[(i + 1) % 3], a[(i + 2) % 3]);
            let side = |v: [f32; 3]| {
                f64::from(q[0] - p[0]) * f64::from(v[1] - p[1])
                    - f64::from(q[1] - p[1]) * f64::from(v[0] - p[0])
            };
            let own = side(r);
            own != 0.0 && b.iter().all(|v| side(*v) * own < 0.0)
        })
    };
    !apart(a, b) && !apart(b, a)
}

/// Whether a body stands on a triangle of the navmesh, high enough to stop a
/// walker and not over his head.
fn stands_on(body: &[[[f32; 3]; 3]], floor: &[[f32; 3]; 3]) -> bool {
    let z = |t: &[[f32; 3]; 3]| {
        let of = || t.iter().map(|p| p[2]);
        (
            of().fold(f32::INFINITY, f32::min),
            of().fold(f32::NEG_INFINITY, f32::max),
        )
    };
    let (low, high) = z(floor);
    body.iter().any(|t| {
        let (from, to) = z(t);
        to > high + KNEE && from < low + HEAD && overlap(t, floor)
    })
}

/// How far a point is from a triangle, seen from above; 0 within.
fn distance(t: &[[f32; 3]; 3], p: [f64; 2]) -> f64 {
    let at = |i: usize| [f64::from(t[i][0]), f64::from(t[i][1])];
    let side = |i: usize| {
        let (a, b) = (at(i), at((i + 1) % 3));
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let sides = [side(0), side(1), side(2)];
    if sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0) {
        return 0.0;
    }
    (0..3)
        .map(|i| {
            let (a, b) = (at(i), at((i + 1) % 3));
            let d = [b[0] - a[0], b[1] - a[1]];
            let long = d[0] * d[0] + d[1] * d[1];
            let u = if long > 0.0 {
                (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / long).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (p[0] - a[0] - u * d[0]).hypot(p[1] - a[1] - u * d[1])
        })
        .fold(f64::INFINITY, f64::min)
}

impl Meshes<'_> {
    fn read(&mut self, cell: Cell) -> Result<(), ConvertError> {
        if !self.read.insert(cell) {
            return Ok(());
        }
        let Some(doc) = self.country.cell(cell.0, cell.1)? else {
            return Ok(());
        };
        let things = self.country.shut(&doc)?;
        for mesh in doc.navmeshes {
            let mut shut: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
            for n in 0..mesh.triangles.len() {
                let Some(corners) = mesh.corners(n) else {
                    continue;
                };
                for thing in things.iter().filter(|t| stands_on(&t.body, &corners)) {
                    shut.entry(n).or_default().insert(thing.name.clone());
                }
            }
            self.by_form.insert(mesh.form.to_string(), self.list.len());
            self.list.push(Mesh { doc: mesh, shut });
        }
        Ok(())
    }

    /// The triangles beside one: over its own links, and over the border of
    /// its mesh into the next.
    fn beside(&mut self, (mesh, triangle): At) -> Result<Vec<At>, ConvertError> {
        let doc = &self.list[mesh].doc;
        let t = doc.triangles[triangle];
        let around = doc.corners(triangle).map(|c| cell_at(middle(&c)));
        let mut own = Vec::new();
        let mut out = Vec::new();
        for (edge, link) in t.links.iter().enumerate() {
            let Ok(link) = usize::try_from(*link) else {
                continue;
            };
            if t.flags >> edge & 1 == 0 {
                own.push((mesh, link));
            } else if let Some(over) = doc.external_links.get(link) {
                out.push((over.navmesh.to_string(), over.triangle as usize));
            }
        }
        for (form, triangle) in out {
            // The next mesh is of this cell or of one round it.
            if !self.by_form.contains_key(&form)
                && let Some((x, y)) = around
            {
                for cell in (-1..=1).flat_map(|i| (-1..=1).map(move |j| (x + i, y + j))) {
                    self.read(cell)?;
                }
            }
            own.extend(self.by_form.get(&form).map(|mesh| (*mesh, triangle)));
        }
        own.retain(|(mesh, n)| *n < self.list[*mesh].doc.triangles.len());
        Ok(own)
    }

    fn corners(&self, (mesh, triangle): At) -> Option<[[f32; 3]; 3]> {
        self.list[mesh].doc.corners(triangle)
    }
}

/// Follows the navmesh from the ground whose hexes have their centres at
/// `from`. `inside`: whether a source point lies in the window; `here`:
/// whether it is reached ground of the map itself; `reached`: of any map of
/// the worldspace.
pub(super) fn way(
    country: &dyn Country,
    from: &[[f64; 2]],
    inside: &dyn Fn([f64; 2]) -> bool,
    here: &dyn Fn([f64; 2]) -> bool,
    reached: &dyn Fn([f64; 2]) -> bool,
) -> Result<Way, ConvertError> {
    let mut meshes = Meshes {
        country,
        read: BTreeSet::new(),
        list: Vec::new(),
        by_form: BTreeMap::new(),
    };
    let cells: BTreeSet<Cell> = from.iter().map(|p| cell_at(*p)).collect();
    for cell in cells {
        meshes.read(cell)?;
    }
    let mut start: BTreeSet<At> = BTreeSet::new();
    for (m, mesh) in meshes.list.iter().enumerate() {
        for n in 0..mesh.doc.triangles.len() {
            if let Some(corners) = mesh.doc.corners(n)
                && from.iter().any(|p| distance(&corners, *p) <= UNDER)
            {
                start.insert((m, n));
            }
        }
    }
    if start.is_empty() {
        return Ok(Way::NoMesh);
    }
    // First only over what lies wholly in the window.
    let mut seen = start.clone();
    let mut queue: VecDeque<At> = start.iter().copied().collect();
    while let Some(at) = queue.pop_front() {
        let Some(corners) = meshes.corners(at) else {
            continue;
        };
        if here(middle(&corners)) {
            return Ok(Way::Inside);
        }
        for next in meshes.beside(at)? {
            let within = meshes.corners(next).is_some_and(|corners| {
                corners
                    .iter()
                    .all(|p| inside([f64::from(p[0]), f64::from(p[1])]))
            });
            if within && seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    // Then anywhere, what is shut last: the fewest things in the way.
    let mut past: BTreeMap<At, BTreeSet<String>> =
        start.iter().map(|at| (*at, BTreeSet::new())).collect();
    let mut ring: VecDeque<(At, usize)> = start.iter().map(|at| (*at, 1)).collect();
    let mut later: VecDeque<(At, usize)> = VecDeque::new();
    while let Some((at, steps)) = ring.pop_front().or_else(|| later.pop_front()) {
        let things = past[&at].clone();
        let Some(corners) = meshes.corners(at) else {
            continue;
        };
        if reached(middle(&corners)) {
            return Ok(if things.is_empty() {
                Way::Round(steps)
            } else {
                Way::Past(things)
            });
        }
        for next in meshes.beside(at)? {
            if past.contains_key(&next) {
                continue;
            }
            let mut with = things.clone();
            with.extend(
                meshes.list[next.0]
                    .shut
                    .get(&next.1)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
            let open = with.is_empty();
            past.insert(next, with);
            if open {
                ring.push_back((next, steps + 1));
            } else {
                later.push_back((next, steps + 1));
            }
        }
    }
    Ok(Way::Nowhere)
}

#[cfg(test)]
mod tests {
    use mir::{CellLocation, FormKey, NavExternalLinkDoc, NavTriangleDoc};

    use super::*;

    /// A strip of eight squares over a cell, 512 wide and 128 deep, each of
    /// two triangles: `2k` and `2k + 1` for square `k`. Its ends lead into
    /// the meshes of the cells beside it when those are named.
    fn strip(cell: i32, last: i32) -> CellDoc {
        let west = cell as f32 * 4096.0;
        let vertices = (0..=8)
            .flat_map(|k| [0.0, 128.0].map(|y| [west + k as f32 * 512.0, y, 0.0]))
            .collect();
        let mut external_links = Vec::new();
        let mut over = |to: i32, triangle: u32| {
            if !(0..=last).contains(&to) {
                return (-1, false);
            }
            external_links.push(NavExternalLinkDoc {
                navmesh: form(to),
                triangle,
            });
            (external_links.len() as i32 - 1, true)
        };
        let mut triangles = Vec::new();
        for k in 0..8_u32 {
            // The low triangle has the square's west side, the high its east.
            let (a, b, c, d) = (2 * k, 2 * k + 1, 2 * k + 2, 2 * k + 3);
            let n = 2 * k as i32;
            let (west, out_west) = if k == 0 {
                over(cell - 1, 15)
            } else {
                (n - 1, false)
            };
            let (east, out_east) = if k == 7 {
                over(cell + 1, 0)
            } else {
                (n + 2, false)
            };
            triangles.push(NavTriangleDoc {
                vertices: [b, a, c],
                links: [west, -1, n + 1],
                flags: u32::from(out_west),
            });
            triangles.push(NavTriangleDoc {
                vertices: [c, d, b],
                links: [east, -1, n],
                flags: u32::from(out_east),
            });
        }
        CellDoc {
            schema_version: 1,
            form: FormKey::new("a.esm", 0x100 + cell as u32),
            editor_id: None,
            name: None,
            location: CellLocation::Exterior {
                worldspace: "w".to_owned(),
                worldspace_form: FormKey::new("a.esm", 0x300),
                x: cell,
                y: 0,
            },
            flags: 0,
            water_height: None,
            land: None,
            references: Vec::new(),
            navmeshes: vec![NavmeshDoc {
                form: form(cell),
                vertices,
                triangles,
                cover_triangles: Vec::new(),
                door_links: Vec::new(),
                external_links,
            }],
        }
    }

    fn form(cell: i32) -> FormKey {
        FormKey::new("a.esm", 0x200 + cell as u32)
    }

    /// Cells 0 to `last` in a row; something may stand at `shut` (x), from
    /// one height to another.
    struct Row {
        last: i32,
        shut: Option<(f32, [f32; 2])>,
    }

    impl Country for Row {
        fn cell(&self, x: i32, y: i32) -> Result<Option<CellDoc>, ConvertError> {
            Ok((y == 0 && (0..=self.last).contains(&x)).then(|| strip(x, self.last)))
        }

        fn shut(&self, _: &CellDoc) -> Result<Vec<Shut>, ConvertError> {
            let wall = |(x, [low, high]): (f32, [f32; 2])| Shut {
                name: "gate".to_owned(),
                body: vec![
                    [[x, -9.0, low], [x, 200.0, low], [x + 9.0, 200.0, high]],
                    [
                        [x, -9.0, low],
                        [x + 9.0, 200.0, high],
                        [x + 9.0, -9.0, high],
                    ],
                ],
            };
            Ok(self.shut.map(wall).into_iter().collect())
        }
    }

    /// The window ends at x 2000; the cut-off ground lies at x 300.
    fn from_window(country: &Row, here: f64, reached: f64) -> Way {
        way(
            country,
            &[[300.0, 60.0]],
            &|p| p[0] < 2000.0,
            &|p| p[0] > here && p[0] < 2000.0,
            &|p| p[0] > reached,
        )
        .unwrap()
    }

    #[test]
    fn a_way_leaves_the_window_and_crosses_into_the_next_cells() {
        let open = Row {
            last: 2,
            shut: None,
        };
        let Way::Round(steps) = from_window(&open, 9e9, 9000.0) else {
            panic!("the strip leads there");
        };
        assert!((30..40).contains(&steps), "{steps}");
        // The next cell's mesh is not joined.
        assert_eq!(
            from_window(
                &Row {
                    last: 0,
                    shut: None
                },
                9e9,
                9000.0
            ),
            Way::Nowhere
        );
    }

    #[test]
    fn ground_joined_inside_the_window_is_shut_by_the_map() {
        let open = Row {
            last: 2,
            shut: None,
        };
        assert_eq!(from_window(&open, 1000.0, 9000.0), Way::Inside);
    }

    #[test]
    fn a_way_past_a_shut_thing_is_none() {
        let gate = |heights| Row {
            last: 2,
            shut: Some((5000.0, heights)),
        };
        assert_eq!(
            from_window(&gate([0.0, 200.0]), 9e9, 9000.0),
            Way::Past(BTreeSet::from(["gate".to_owned()]))
        );
        // Over his head, or a sill he steps over.
        for heights in [[150.0, 300.0], [0.0, 20.0]] {
            assert!(matches!(
                from_window(&gate(heights), 9e9, 9000.0),
                Way::Round(_)
            ));
        }
        // Behind the goal it is no matter.
        assert!(matches!(
            from_window(&gate([0.0, 200.0]), 9e9, 3000.0),
            Way::Round(_)
        ));
    }

    #[test]
    fn ground_without_a_mesh_says_so() {
        let open = Row {
            last: 0,
            shut: None,
        };
        let far = way(&open, &[[300.0, 900.0]], &|_| true, &|_| false, &|_| true);
        assert_eq!(far.unwrap(), Way::NoMesh);
    }
}
