//! Checks a finished layer: can the hero step onto every exit?
//!
//! ```text
//! cargo run --release -p map-builder --example exits_entered -- \
//!     <out>/mods/mojave [<exits.tsv of an older world>] > exits.tsv
//! ```
//!
//! Every map of the layer is read as the engine reads it, and an exit (grids
//! side by side that lead to the same elevation of the same map) asks the
//! engine's own movement rule ([`map_builder::islands::engine_blocked`]) for
//! each of its hexes: is the hex free, and does a free hex that is no exit
//! lie beside it to step from? Things that move or open (people, doors) stop
//! nobody for good; they are counted apart. A line per exit: what was found,
//! map, elevation, the map, elevation and hexes it leads to, its hexes, those
//! that can be entered, what stands in the way of the others, and for one
//! that is `SHUT` the other exits it lies behind.
//!
//! - `ok`: every hex can be entered;
//! - `part`: some can, some cannot;
//! - `moves`: only people or doors stand in the way of all of them;
//! - `SHUT`: no hex can be entered.
//!
//! Where a `SHUT` exit leads, somebody may still come another way: the last
//! column names a map from which an exit that can be entered arrives on the
//! same piece of ground, or the entrance of the map there, or says `NO OTHER
//! WAY`. Those with none are listed again on the error output, and so are the
//! exits that people or doors fill.
//!
//! Ends with 1 when an exit is `SHUT` that was not in the older world's list
//! (without one: when any is), or a map cannot be read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use map_builder::islands::{Components, components, engine_blocked, on_border, stops_movement};
use map_builder::read_layer;
use map_builder::walk::neighbours;
use vault_formats::map::{MapFile, MapObject, ObjectDetail, ObjectState};
use vault_formats::pro::BasicFlags;
use vault_formats::{ByteSource, Fid, GameProfile, LocalPrototypeCatalog, MemoryDir};

/// Whether the object moves away or opens: a person or a door.
fn gives_way(object: &MapObject) -> bool {
    let door = matches!(
        object.state,
        ObjectState::Other {
            detail: ObjectDetail::Door { .. },
            ..
        }
    );
    door || Fid(object.art_id).category() == 1
}

/// The hexes of `grid` a walker can step onto from ground that is no exit.
fn entered(grid: &BTreeSet<i32>, exits: &BTreeSet<i32>, blocked: &[bool]) -> Vec<i32> {
    grid.iter()
        .copied()
        .filter(|h| {
            !blocked[*h as usize]
                && neighbours(*h)
                    .any(|n| !blocked[n as usize] && !exits.contains(&n) && !on_border(n))
        })
        .collect()
}

/// The grids of one elevation (hex to where it leads) as exits: hexes side by
/// side that lead to the same elevation of the same map.
fn exits_of(grids: &BTreeMap<i32, (i32, i32, i32)>) -> Vec<BTreeSet<i32>> {
    let mut left: BTreeSet<i32> = grids.keys().copied().collect();
    let mut out = Vec::new();
    while let Some(first) = left.pop_first() {
        let to = |h: &i32| (grids[h].0, grids[h].1);
        let mut one = BTreeSet::from([first]);
        let mut waiting = vec![first];
        while let Some(h) = waiting.pop() {
            for n in neighbours(h) {
                if left.contains(&n) && to(&n) == to(&first) {
                    left.remove(&n);
                    one.insert(n);
                    waiting.push(n);
                }
            }
        }
        out.push(one);
    }
    out
}

/// One exit of the layer.
struct Way {
    found: &'static str,
    from: (i32, usize),
    to: (i32, i32),
    arrivals: BTreeSet<i32>,
    grid: BTreeSet<i32>,
    entered: Vec<i32>,
    blocked_by: Vec<String>,
}

/// The pieces of ground an arrival reaches: its own hex's, or, when
/// something stands on it, those beside it.
fn pieces(ground: &Components, hexes: impl IntoIterator<Item = i32>) -> BTreeSet<u32> {
    hexes
        .into_iter()
        .flat_map(|h| match ground.of(h) {
            Some(one) => vec![one as u32],
            None => neighbours(h)
                .filter_map(|n| ground.of(n))
                .map(|p| p as u32)
                .collect(),
        })
        .collect()
}

/// How often each pair of floors is joined by an exit nobody can enter, in a
/// list this tool wrote.
fn shut_before(text: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let row: Vec<&str> = line.split('\t').collect();
        if let ["SHUT", map, e, to, to_e, ..] = row.as_slice() {
            *out.entry(format!("{map} {e} -> {to} {to_e}")).or_default() += 1;
        }
    }
    out
}

fn list(hexes: impl IntoIterator<Item = i32>) -> String {
    let names: Vec<String> = hexes.into_iter().map(|h| h.to_string()).collect();
    names.join(",")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (layer, before) = match args.as_slice() {
        [_, layer] => (layer, None),
        [_, layer, before] => (layer, Some(before)),
        _ => {
            eprintln!("usage: exits_entered <layer dir> [<older exits.tsv>]");
            std::process::exit(2);
        }
    };
    let before = before.map(|p| shut_before(&std::fs::read_to_string(p).expect("the older list")));
    let layer = read_layer(Path::new(layer)).expect("the layer");
    let files = layer.files();
    let tree = MemoryDir::new(files.iter().map(|(path, bytes)| {
        let bytes = ByteSource::new(bytes.clone()).expect("a file");
        (path.clone(), bytes)
    }))
    .expect("the files");
    let catalog = LocalPrototypeCatalog::for_game(&tree, GameProfile::Fallout2);
    let maps = &layer.manifest().maps;
    let stem = |number: i32| {
        maps.iter()
            .find(|m| m.number as i32 == number)
            .map_or(number.to_string(), |m| {
                m.file.trim_end_matches(".map").to_owned()
            })
    };
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ways: Vec<Way> = Vec::new();
    let mut grounds: BTreeMap<(i32, i32), Components> = BTreeMap::new();
    let mut entrances: BTreeMap<(i32, i32), i32> = BTreeMap::new();
    let mut unread = 0;
    for map in maps {
        let Some(bytes) = files.get(&format!("maps/{}", map.file)) else {
            continue;
        };
        let parsed = match MapFile::parse_for(bytes, &catalog, GameProfile::Fallout2) {
            Ok(parsed) => parsed,
            Err(error) => {
                eprintln!("{}: {error}", map.file);
                unread += 1;
                continue;
            }
        };
        let number = map.number as i32;
        let entry = &parsed.header;
        entrances.insert((number, entry.entry_elevation as i32), entry.entry_hex);
        for (e, objects) in parsed.objects.elevations.iter().enumerate() {
            let standing: Vec<MapObject> =
                objects.iter().filter(|o| !gives_way(o)).cloned().collect();
            let still = engine_blocked(&standing);
            let mut grids: BTreeMap<i32, (i32, i32, i32)> = BTreeMap::new();
            for object in objects {
                if let ObjectState::Other {
                    detail:
                        ObjectDetail::ExitGrid {
                            map: to,
                            hex,
                            elevation,
                            ..
                        },
                    ..
                } = &object.state
                    && let Some(at) = object.hex
                {
                    grids.insert(at, (*to, *elevation, *hex));
                }
            }
            let exits: BTreeSet<i32> = grids.keys().copied().collect();
            // Nobody walks across an exit.
            let ground = components(|h| !still[h as usize] && !exits.contains(&h));
            grounds.insert((number, e as i32), ground);
            if grids.is_empty() {
                continue;
            }
            let all = engine_blocked(objects);
            for grid in &exits_of(&grids) {
                let Some(to) = grid.first().map(|h| grids[h]) else {
                    continue;
                };
                let arrivals: BTreeSet<i32> = grid.iter().map(|h| grids[h].2).collect();
                let now = entered(grid, &exits, &all);
                let later = entered(grid, &exits, &still);
                let found = if now.len() == grid.len() {
                    "ok"
                } else if !now.is_empty() {
                    "part"
                } else if !later.is_empty() {
                    "moves"
                } else {
                    "SHUT"
                };
                *counts.entry(found).or_default() += 1;
                let mut way: BTreeSet<String> = BTreeSet::new();
                for h in grid.iter().filter(|h| !now.contains(h)) {
                    let around: BTreeSet<i32> = neighbours(*h).collect();
                    for o in objects {
                        let Some(at) = o.hex else { continue };
                        let wide = o.flags.contains(BasicFlags::MULTIHEX);
                        if stops_movement(o.flags, o.art_id)
                            && (at == *h || wide && around.contains(&at))
                        {
                            way.insert(format!(
                                "{h}: pid {:08x} art {:08x} at {at}{}{}",
                                o.pid,
                                o.art_id,
                                if wide { " wide" } else { "" },
                                if gives_way(o) { " gives way" } else { "" },
                            ));
                        }
                    }
                }
                if found == "SHUT" {
                    let behind: BTreeSet<i32> = grid
                        .iter()
                        .flat_map(|h| neighbours(*h))
                        .filter(|n| exits.contains(n) && !grid.contains(n))
                        .collect();
                    if !behind.is_empty() {
                        way.insert(format!("behind the exits {}", list(behind)));
                    }
                }
                ways.push(Way {
                    found,
                    from: (number, e),
                    to: (to.0, to.1),
                    arrivals,
                    grid: grid.clone(),
                    entered: now,
                    blocked_by: way.into_iter().collect(),
                });
            }
        }
    }
    // Which pieces of ground an exit that can be entered arrives on.
    let mut reached: BTreeMap<(i32, i32, u32), BTreeSet<i32>> = BTreeMap::new();
    let arrives = |to: (i32, i32), hexes: &BTreeSet<i32>| {
        grounds
            .get(&to)
            .map(|g| pieces(g, hexes.iter().copied()))
            .unwrap_or_default()
    };
    for way in ways.iter().filter(|w| w.found != "SHUT") {
        for piece in arrives(way.to, &way.arrivals) {
            let from = reached.entry((way.to.0, way.to.1, piece)).or_default();
            from.insert(way.from.0);
        }
    }
    let mut shut: BTreeMap<String, usize> = BTreeMap::new();
    let mut told: Vec<String> = Vec::new();
    for way in &ways {
        let from = stem(way.from.0);
        let to = stem(way.to.0);
        let mut other = String::new();
        if way.found == "SHUT" {
            let there = arrives(way.to, &way.arrivals);
            let entrance = entrances
                .get(&way.to)
                .map(|h| arrives(way.to, &BTreeSet::from([*h])))
                .is_some_and(|p| !p.is_disjoint(&there));
            let by: BTreeSet<i32> = there
                .iter()
                .filter_map(|p| reached.get(&(way.to.0, way.to.1, *p)))
                .flatten()
                .copied()
                .collect();
            other = if by.contains(&way.from.0) {
                format!("also from {from}")
            } else if let Some(map) = by.first() {
                format!("also from {}", stem(*map))
            } else if entrance {
                "the map's entrance".to_owned()
            } else {
                "NO OTHER WAY".to_owned()
            };
            let key = format!("{from} {} -> {to} {}", way.from.1, way.to.1);
            *shut.entry(key).or_default() += 1;
        }
        let line = format!(
            "{}\t{from}\t{}\t{to}\t{}\t{}\t{}\t{}\t{}\t{other}",
            way.found,
            way.from.1,
            way.to.1,
            list(way.arrivals.iter().copied()),
            list(way.grid.iter().copied()),
            list(way.entered.iter().copied()),
            way.blocked_by.join("; ")
        );
        println!("{line}");
        if other == "NO OTHER WAY" || way.found == "moves" {
            told.push(line);
        }
    }
    eprintln!("{counts:?}, {unread} maps not read");
    eprintln!(
        "no other way there, or filled by people or doors: {}",
        told.len()
    );
    for line in &told {
        eprintln!("  {line}");
    }
    let old = before.unwrap_or_default();
    let more: Vec<&String> = shut
        .iter()
        .filter(|(key, n)| *n > old.get(*key).unwrap_or(&0))
        .map(|(key, _)| key)
        .collect();
    for key in &more {
        eprintln!("NEWLY SHUT: {key}");
    }
    if !more.is_empty() || unread > 0 {
        std::process::exit(1);
    }
}
