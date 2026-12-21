//! Dimension 8, reachability: the gameplay placements a walker reaches
//! from a map's entrance (the wave N+7 map review's measure, as a tool).
//!
//! **Which placements.** The map stage's `level assignment:` lines under a
//! map's `## Levels` in `map-report.md` (`<ref> placed on level <k> (...)`;
//! the critter lines are not placements of the map's own level split).
//! Each is looked up in `map-placements.json` on its map.
//!
//! **The walk** of each written map, by the engine's movement rule (as
//! `route::WalkMap`): an object stops movement when its art is critter,
//! scenery or wall art and it is neither hidden nor non-blocking, a
//! multi-hex one its six neighbours too. On every elevation the free hexes
//! that are not exit grids fall into **components** (border hexes are
//! reached but never left). An exit grid belongs to the components of its
//! free neighbours. A component is **reached** when it holds the map's
//! entry hex, or an exit grid of a reached component leads into it on the
//! same map (stairs, doors within the map).
//!
//! **A placement** stands in the components of its own hex and its six
//! neighbours. In the first that applies:
//! - `not placed`: the map stage did not place it;
//! - `reached` (a hidden placement too: a script shows it where the
//!   player walks);
//! - `hidden`: the written object is hidden (an enable group, by design)
//!   and not in a reached component;
//! - `no free hex`: neither its hex nor a neighbour is free (E);
//! - `another map's door`: only another map's exit grid arrives there (C);
//! - `unlinked level`: its elevation is joined to the entry's by no exit
//!   grid of the map (A);
//! - `stairs from an island`: a grid of the same map arrives there, from a
//!   component the entrance never reaches (B);
//! - `island with exits`: it holds exit grids, but nothing leads in (D);
//! - `sealed`: no exit and nothing leads in (G).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::mod_manifest::{MANIFEST, ModManifest};
use vault_formats::pro::BasicFlags;
use vault_formats::pro_catalog::LocalPrototypeCatalog;
use vault_formats::vfs::{ByteSource, MemoryDir, MemoryMount};
use vault_formats::{Fid, GameProfile, HexGrid};

use crate::route::{Exit, HEXES};

/// The classes of a placement, in the order they are decided.
pub const CLASSES: [&str; 10] = [
    REACHED,
    HIDDEN,
    NOT_PLACED,
    NO_FREE_HEX,
    OTHER_MAP,
    UNLINKED_LEVEL,
    STAIRS_FROM_ISLAND,
    ISLAND_WITH_EXITS,
    SEALED,
    NO_MAP,
];
pub const REACHED: &str = "reached";
pub const HIDDEN: &str = "hidden";
pub const NOT_PLACED: &str = "not placed";
pub const NO_FREE_HEX: &str = "no free hex";
pub const OTHER_MAP: &str = "another map's door";
pub const UNLINKED_LEVEL: &str = "unlinked level";
pub const STAIRS_FROM_ISLAND: &str = "stairs from an island";
pub const ISLAND_WITH_EXITS: &str = "island with exits";
pub const SEALED: &str = "sealed";
/// The placement's map is not among the written maps.
pub const NO_MAP: &str = "map not written";

/// One elevation of a written map, as a walker sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elevation {
    /// Per hex: something there stops movement.
    pub blocked: Vec<bool>,
    /// Exit grids.
    pub exits: Vec<Exit>,
}

impl Default for Elevation {
    fn default() -> Self {
        Self {
            blocked: vec![false; HEXES],
            exits: Vec::new(),
        }
    }
}

/// A written map: its number, entry and three elevations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapGrid {
    pub stem: String,
    pub number: i32,
    pub entry_hex: i32,
    pub entry_elevation: usize,
    pub elevations: [Elevation; 3],
}

/// One gameplay placement to classify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub reference: String,
    pub map: String,
    /// Where the map stage placed it (`None`: not placed), and whether
    /// the written object is hidden.
    pub at: Option<(usize, i32)>,
    pub hidden: bool,
}

fn in_grid(hex: i32) -> bool {
    (0..HEXES as i32).contains(&hex)
}

fn neighbours(hex: i32) -> impl Iterator<Item = i32> {
    (0..6u8).filter_map(move |o| HexGrid::neighbor(hex, o).ok().flatten())
}

fn border(hex: i32) -> bool {
    HexGrid::coordinates(hex)
        .map(|[c, r]| c == 0 || r == 0 || c == 199 || r == 199)
        .unwrap_or(true)
}

/// Components of one elevation: per hex its component (`-1`: none), and
/// the component count.
fn components(e: &Elevation) -> (Vec<i32>, usize) {
    let mut exit = vec![false; HEXES];
    for x in &e.exits {
        if in_grid(x.hex) {
            exit[x.hex as usize] = true;
        }
    }
    let free = |h: i32| in_grid(h) && !e.blocked[h as usize] && !exit[h as usize];
    let mut label = vec![-1; HEXES];
    let mut count = 0usize;
    for start in 0..HEXES as i32 {
        if label[start as usize] >= 0 || !free(start) {
            continue;
        }
        let id = count as i32;
        count += 1;
        label[start as usize] = id;
        let mut queue = VecDeque::from([start]);
        while let Some(h) = queue.pop_front() {
            if border(h) {
                continue;
            }
            for n in neighbours(h) {
                if label[n as usize] < 0 && free(n) {
                    label[n as usize] = id;
                    queue.push_back(n);
                }
            }
        }
    }
    (label, count)
}

/// The components at a hex: its own, else those of its neighbours.
fn comps_at(label: &[i32], hex: i32) -> BTreeSet<i32> {
    let mut out = BTreeSet::new();
    if !in_grid(hex) {
        return out;
    }
    if label[hex as usize] >= 0 {
        out.insert(label[hex as usize]);
        return out;
    }
    for n in neighbours(hex) {
        if label[n as usize] >= 0 {
            out.insert(label[n as usize]);
        }
    }
    out
}

/// What the walk of one map found.
#[derive(Debug, Clone, Default)]
pub struct MapWalk {
    /// Per elevation, the component of each hex.
    labels: Vec<Vec<i32>>,
    /// (elevation, component) reached from the entrance.
    reached: BTreeSet<(usize, i32)>,
    /// Arrived in by another map's grid.
    from_other: BTreeSet<(usize, i32)>,
    /// Arrived in by a grid of the same map.
    from_same: BTreeSet<(usize, i32)>,
    /// Touching an exit grid.
    with_exits: BTreeSet<(usize, i32)>,
    /// Elevations joined to the entry's by the map's own grids.
    joined: BTreeSet<usize>,
}

/// Walks one map. `arrivals` are the (elevation, hex) where other maps'
/// exit grids arrive on it.
pub fn walk(map: &MapGrid, arrivals: &[(usize, i32)]) -> MapWalk {
    let mut out = MapWalk::default();
    let mut grid_comps: Vec<Vec<(Exit, BTreeSet<i32>)>> = Vec::new();
    for e in &map.elevations {
        let (label, _) = components(e);
        let mut grids = Vec::new();
        for x in &e.exits {
            let mut touch = BTreeSet::new();
            if in_grid(x.hex) {
                for n in neighbours(x.hex) {
                    if label[n as usize] >= 0 {
                        touch.insert(label[n as usize]);
                    }
                }
            }
            grids.push((*x, touch));
        }
        out.labels.push(label);
        grid_comps.push(grids);
    }
    let own = |x: &Exit| x.to_map == map.number && (0..3).contains(&x.to_elevation);
    // The elevations the map's own grids join.
    let mut edges: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (e, grids) in grid_comps.iter().enumerate() {
        for (x, touch) in grids {
            for c in touch {
                out.with_exits.insert((e, *c));
            }
            if own(x) {
                let to = x.to_elevation as usize;
                edges.entry(e).or_default().insert(to);
                edges.entry(to).or_default().insert(e);
                for c in comps_at(&out.labels[to], x.to_hex) {
                    out.from_same.insert((to, c));
                }
            }
        }
    }
    let entry_e = map.entry_elevation.min(2);
    let mut stack = vec![entry_e];
    while let Some(e) = stack.pop() {
        if out.joined.insert(e) {
            stack.extend(edges.get(&e).into_iter().flatten().copied());
        }
    }
    for &(e, hex) in arrivals {
        if e < 3 {
            for c in comps_at(&out.labels[e], hex) {
                out.from_other.insert((e, c));
            }
        }
    }
    let mut work: Vec<(usize, i32)> = comps_at(&out.labels[entry_e], map.entry_hex)
        .into_iter()
        .map(|c| (entry_e, c))
        .collect();
    while let Some((e, c)) = work.pop() {
        if !out.reached.insert((e, c)) {
            continue;
        }
        for (x, touch) in &grid_comps[e] {
            if !touch.contains(&c) || !own(x) {
                continue;
            }
            let to = x.to_elevation as usize;
            for next in comps_at(&out.labels[to], x.to_hex) {
                if !out.reached.contains(&(to, next)) {
                    work.push((to, next));
                }
            }
        }
    }
    out
}

/// The class of one placement on its walked map.
pub fn classify(p: &Placement, walk: Option<&MapWalk>) -> &'static str {
    let Some((e, hex)) = p.at else {
        return NOT_PLACED;
    };
    // A hidden placement in a reached region counts as reached (a script
    // shows it where the player can walk); otherwise it is hidden, not one
    // of the walk's faults.
    let hidden = |class: &'static str| if p.hidden { HIDDEN } else { class };
    let Some(w) = walk else {
        return hidden(NO_MAP);
    };
    if e > 2 {
        return hidden(NO_FREE_HEX);
    }
    let label = &w.labels[e];
    let mut comps = BTreeSet::new();
    if in_grid(hex) {
        if label[hex as usize] >= 0 {
            comps.insert(label[hex as usize]);
        }
        for n in neighbours(hex) {
            if label[n as usize] >= 0 {
                comps.insert(label[n as usize]);
            }
        }
    }
    if comps.is_empty() {
        return hidden(NO_FREE_HEX);
    }
    let any = |set: &BTreeSet<(usize, i32)>| comps.iter().any(|c| set.contains(&(e, *c)));
    if any(&w.reached) {
        REACHED
    } else if p.hidden {
        HIDDEN
    } else if any(&w.from_other) {
        OTHER_MAP
    } else if !w.joined.contains(&e) {
        UNLINKED_LEVEL
    } else if any(&w.from_same) {
        STAIRS_FROM_ISLAND
    } else if any(&w.with_exits) {
        ISLAND_WITH_EXITS
    } else {
        SEALED
    }
}

/// Classifies every placement: walks each map that holds one, with the
/// arrivals of every map's grids.
pub fn classify_all(maps: &[MapGrid], placements: &[Placement]) -> Vec<&'static str> {
    let wanted: BTreeSet<&str> = placements.iter().map(|p| p.map.as_str()).collect();
    let mut arrivals: BTreeMap<i32, Vec<(usize, i32)>> = BTreeMap::new();
    for m in maps {
        for e in &m.elevations {
            for x in &e.exits {
                if x.to_map != m.number && (0..3).contains(&x.to_elevation) {
                    arrivals
                        .entry(x.to_map)
                        .or_default()
                        .push((x.to_elevation as usize, x.to_hex));
                }
            }
        }
    }
    let mut walks: BTreeMap<&str, MapWalk> = BTreeMap::new();
    for m in maps {
        if wanted.contains(m.stem.as_str()) {
            let empty = Vec::new();
            let a = arrivals.get(&m.number).unwrap_or(&empty);
            walks.insert(m.stem.as_str(), walk(m, a));
        }
    }
    placements
        .iter()
        .map(|p| classify(p, walks.get(p.map.as_str())))
        .collect()
}

/// The gameplay placements' references of a `map-report.md`, by map stem,
/// in file order.
pub fn level_assignments(report: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut map: Option<String> = None;
    for line in report.lines() {
        if let Some(rest) = line.strip_prefix("# Map `maps/") {
            map = rest.split_once(".map`").map(|(stem, _)| stem.to_owned());
            continue;
        }
        let Some(rest) = line.strip_prefix("- level assignment: ") else {
            continue;
        };
        let Some((reference, tail)) = rest.split_once(' ') else {
            continue;
        };
        if !tail.starts_with("placed on level") {
            continue;
        }
        if let Some(m) = &map {
            out.push((m.clone(), reference.to_owned()));
        }
    }
    out
}

/// Reads every map of a written layer (`layer`: the folder holding
/// `vault-mod.toml`), only the manifest, `maps/` and `proto/`; the maps
/// named in `only` when given.
pub fn read_maps(layer: &Path, only: Option<&BTreeSet<String>>) -> Result<Vec<MapGrid>, String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let manifest_path = layer.join(MANIFEST);
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| io(&manifest_path, e))?;
    let manifest = ModManifest::parse(&text).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let mut entries: Vec<(String, ByteSource)> = Vec::new();
    let mut stack = vec![layer.join("proto")];
    while let Some(folder) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(relative) = path.strip_prefix(layer) else {
                continue;
            };
            let relative = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = std::fs::read(&path).map_err(|e| io(&path, e))?;
            let source = ByteSource::new(bytes).map_err(|e| format!("{relative}: {e}"))?;
            entries.push((relative, source));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let tree = MemoryDir::new(entries).map_err(|e| format!("proto: {e}"))?;
    let provider = MemoryMount {
        profile: GameProfile::Fallout2,
        loose: Some(tree),
        ..MemoryMount::default()
    }
    .mount()
    .map_err(|e| format!("proto: {e}"))?;
    let catalog = LocalPrototypeCatalog::for_game(&provider, GameProfile::Fallout2);
    let mut maps = Vec::new();
    for registration in &manifest.maps {
        let stem = registration
            .file
            .strip_suffix(".map")
            .unwrap_or(&registration.file)
            .to_owned();
        if only.is_some_and(|o| !o.contains(&stem)) {
            continue;
        }
        let path = layer.join("maps").join(&registration.file);
        let bytes = std::fs::read(&path).map_err(|e| io(&path, e))?;
        let parsed = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut elevations: [Elevation; 3] = Default::default();
        for (e, list) in parsed.objects.elevations.iter().enumerate().take(3) {
            let grid = &mut elevations[e];
            for object in list {
                let Some(hex) = object.hex.filter(|h| in_grid(*h)) else {
                    continue;
                };
                if let ObjectState::Other {
                    detail:
                        ObjectDetail::ExitGrid {
                            map: to,
                            hex: at,
                            elevation: to_e,
                            ..
                        },
                    ..
                } = &object.state
                {
                    grid.exits.push(Exit {
                        hex,
                        to_map: *to,
                        to_hex: *at,
                        to_elevation: *to_e,
                    });
                }
                let stops = object.flags.0 & (BasicFlags::HIDDEN.0 | BasicFlags::NONBLOCKING.0)
                    == 0
                    && matches!(Fid(object.art_id).category(), 1..=3);
                if !stops {
                    continue;
                }
                grid.blocked[hex as usize] = true;
                if object.flags.contains(BasicFlags::MULTIHEX) {
                    for n in neighbours(hex) {
                        grid.blocked[n as usize] = true;
                    }
                }
            }
            grid.exits.sort_unstable();
        }
        maps.push(MapGrid {
            stem,
            number: registration.number as i32,
            entry_hex: parsed.header.entry_hex,
            entry_elevation: parsed.header.entry_elevation.clamp(0, 2) as usize,
            elevations,
        });
    }
    Ok(maps)
}
