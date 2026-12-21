//! Why placements of a written layer are not reached on foot.
//!
//! ```text
//! cargo run --release -p map-builder --example reach_causes -- \
//!     <layer dir> <placements.tsv> > causes.tsv
//! ```
//!
//! `placements.tsv` has one placement per line: map stem, elevation, hex,
//! reference, hidden (`0` or `1`) and a free label, tab separated (made
//! from `map-placements.json`). Each map is read once, by the engine's
//! movement rule (`route::WalkMap` in `mojave-convert`): an object stops
//! movement when its art is critter, scenery or wall art and it is neither
//! hidden nor non-blocking, a multi-hex one its neighbours too.
//!
//! A map is **reached** from its entrance and from every hex another map's
//! exit grid arrives on; walking floods free hexes, and stepping on one of
//! the map's own exit grids to another of its elevations reaches that
//! grid's arrival. A placement is reached when its hex or a free neighbour
//! is. Each other placement gets one cause:
//!
//! - `hidden`: written hidden (an enable group, a script enables it);
//! - `unlinked`: on an elevation no grid of its map leads to and no other
//!   map arrives on (A);
//! - `no-free-hex`: its hex and every neighbour stop movement (E);
//! - `arrival-island`: its component, flooded without crossing grids,
//!   holds an arrival (stairs or a door lead in) from somewhere the
//!   entrance never reaches (B);
//! - `exit-island`: it holds exit grids but no arrival (D);
//! - `sealed`: it holds neither (G).
//!
//! Prints each input line with `reached` or the cause appended, then a
//! summary per cause and per label on stderr. Counts and hex numbers only.
//! With `REACH_SIZES` set, an island cause is followed by its component's
//! size in hexes.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, Write};
use std::path::Path;

use map_builder::read_layer;
use map_builder::walk::{HEXES, neighbours};
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::pro::BasicFlags;
use vault_formats::{ByteSource, Fid, GameProfile, LocalPrototypeCatalog, MemoryDir};

/// One elevation of a written map.
#[derive(Default)]
struct Elevation {
    blocked: Vec<bool>,
    /// Exit grid hex to (map number, elevation, hex).
    exits: BTreeMap<i32, (i32, usize, i32)>,
}

struct WalkMap {
    number: i32,
    entry: (usize, i32),
    elevations: Vec<Elevation>,
}

fn in_grid(hex: i32) -> bool {
    (0..HEXES as i32).contains(&hex)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: reach_causes <layer dir> <placements.tsv>");
        std::process::exit(2);
    }
    let layer = read_layer(Path::new(&args[1])).expect("layer");
    let files = layer.files();
    let tree = MemoryDir::new(
        files
            .iter()
            .filter(|(p, _)| p.ends_with(".pro") || p.ends_with(".lst"))
            .map(|(p, b)| (p.clone(), ByteSource::new(b.clone()).unwrap())),
    )
    .unwrap();
    let catalog = LocalPrototypeCatalog::for_game(&tree, GameProfile::Fallout2);
    let mut maps: BTreeMap<String, WalkMap> = BTreeMap::new();
    for entry in &layer.manifest().maps {
        let path = format!("maps/{}", entry.file);
        let Some(bytes) = files.get(&path) else {
            continue;
        };
        let Ok(parsed) = MapFile::parse_for(bytes, &catalog, GameProfile::Fallout2) else {
            eprintln!("{path}: does not parse");
            continue;
        };
        let mut elevations = Vec::new();
        for list in &parsed.objects.elevations {
            let mut e = Elevation {
                blocked: vec![false; HEXES],
                ..Elevation::default()
            };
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
                    e.exits
                        .insert(hex, (*to, (*to_e).clamp(0, 2) as usize, *at));
                }
                let stops = object.flags.0 & (BasicFlags::HIDDEN.0 | BasicFlags::NONBLOCKING.0)
                    == 0
                    && matches!(Fid(object.art_id).category(), 1..=3);
                if stops {
                    e.blocked[hex as usize] = true;
                    if object.flags.contains(BasicFlags::MULTIHEX) {
                        for n in neighbours(hex) {
                            e.blocked[n as usize] = true;
                        }
                    }
                }
            }
            elevations.push(e);
        }
        let stem = entry.file.trim_end_matches(".map").to_owned();
        maps.insert(
            stem,
            WalkMap {
                number: entry.number as i32,
                entry: (
                    parsed.header.entry_elevation.clamp(0, 2) as usize,
                    parsed.header.entry_hex,
                ),
                elevations,
            },
        );
    }
    let by_number: BTreeMap<i32, &str> = maps
        .iter()
        .map(|(stem, m)| (m.number, stem.as_str()))
        .collect();
    // Arrivals into each map from other maps, and from its own elevations.
    let mut foreign: BTreeMap<&str, BTreeSet<(usize, i32)>> = BTreeMap::new();
    let mut own: BTreeMap<&str, BTreeSet<(usize, i32)>> = BTreeMap::new();
    for (stem, m) in &maps {
        for e in &m.elevations {
            for (to, to_e, at) in e.exits.values() {
                let Some(target) = by_number.get(to) else {
                    continue;
                };
                let set = if *to == m.number {
                    own.entry(stem.as_str()).or_default()
                } else {
                    foreign.entry(*target).or_default()
                };
                set.insert((*to_e, *at));
            }
        }
    }
    // Reach per map.
    let mut reached: BTreeMap<&str, Vec<Vec<bool>>> = BTreeMap::new();
    for (stem, m) in &maps {
        let mut seen = vec![vec![false; HEXES]; m.elevations.len()];
        let mut seeds: VecDeque<(usize, i32)> = VecDeque::new();
        seeds.push_back(m.entry);
        seeds.extend(foreign.get(stem.as_str()).into_iter().flatten().copied());
        while let Some((e, hex)) = seeds.pop_front() {
            let Some(el) = m.elevations.get(e) else {
                continue;
            };
            if !in_grid(hex) || seen[e][hex as usize] {
                continue;
            }
            seen[e][hex as usize] = true;
            let mut queue = VecDeque::from([hex]);
            while let Some(at) = queue.pop_front() {
                if let Some((to, to_e, to_hex)) = el.exits.get(&at)
                    && at != hex
                {
                    if *to == m.number {
                        seeds.push_back((*to_e, *to_hex));
                    }
                    continue;
                }
                for n in neighbours(at) {
                    let u = n as usize;
                    if !seen[e][u] && (!el.blocked[u] || el.exits.contains_key(&n)) {
                        seen[e][u] = true;
                        queue.push_back(n);
                    }
                }
            }
        }
        reached.insert(stem.as_str(), seen);
    }

    let input = std::fs::File::open(&args[2]).expect("placements");
    let mut out = std::io::stdout().lock();
    let mut summary: BTreeMap<(String, String), usize> = BTreeMap::new();
    let sizes = std::env::var_os("REACH_SIZES").is_some();
    for line in std::io::BufReader::new(input).lines() {
        let line = line.expect("line");
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            continue;
        }
        let (stem, e, hex, hidden, label) = (
            f[0],
            f[1].parse::<usize>().unwrap_or(0),
            f[2].parse::<i32>().unwrap_or(-1),
            f[4] == "1",
            f[5],
        );
        let mut component: Option<usize> = None;
        let cause = match (maps.get(stem), reached.get(stem)) {
            (Some(m), Some(r)) if e < m.elevations.len() && in_grid(hex) => {
                let el = &m.elevations[e];
                let free = |h: i32| !el.blocked[h as usize];
                let near: Vec<i32> = std::iter::once(hex).chain(neighbours(hex)).collect();
                if near
                    .iter()
                    .any(|h| r[e][*h as usize] && (free(*h) || *h == hex))
                {
                    "reached"
                } else if hidden {
                    "hidden"
                } else if e != m.entry.0
                    && !own
                        .get(stem)
                        .is_some_and(|s| s.iter().any(|(te, _)| *te == e))
                    && !foreign
                        .get(stem)
                        .is_some_and(|s| s.iter().any(|(te, _)| *te == e))
                {
                    "unlinked"
                } else if let Some(start) = near.iter().copied().find(|h| free(*h)) {
                    // The component, without crossing grids.
                    let mut seen = vec![false; HEXES];
                    seen[start as usize] = true;
                    let mut queue = VecDeque::from([start]);
                    let (mut arrival, mut exit) = (false, false);
                    let mut size = 0usize;
                    let arrivals: BTreeSet<i32> = own
                        .get(stem)
                        .into_iter()
                        .flatten()
                        .chain(foreign.get(stem).into_iter().flatten())
                        .filter(|(te, _)| *te == e)
                        .map(|(_, h)| *h)
                        .collect();
                    while let Some(at) = queue.pop_front() {
                        arrival |= arrivals.contains(&at);
                        size += 1;
                        if el.exits.contains_key(&at) {
                            exit = true;
                            continue;
                        }
                        for n in neighbours(at) {
                            let u = n as usize;
                            if !seen[u] && (free(n) || el.exits.contains_key(&n)) {
                                seen[u] = true;
                                queue.push_back(n);
                            }
                        }
                    }
                    if sizes {
                        component = Some(size);
                    }
                    match (arrival, exit) {
                        (true, _) => "arrival-island",
                        (false, true) => "exit-island",
                        (false, false) => "sealed",
                    }
                } else {
                    "no-free-hex"
                }
            }
            _ => "no-map",
        };
        *summary
            .entry((label.to_owned(), cause.to_owned()))
            .or_default() += 1;
        match component {
            Some(n) => writeln!(out, "{line}\t{cause}\t{n}"),
            None => writeln!(out, "{line}\t{cause}"),
        }
        .expect("write");
    }
    for ((label, cause), n) in summary {
        eprintln!("{label}\t{cause}\t{n}");
    }
}
