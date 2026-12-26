//! Walks a built layer with the ways of contracts 14.82 shut and open.
//!
//! ```text
//! cargo run --release -p mojave-convert --example closed_ways -- \
//!     <out>/mods/mojave <ways.json> <roots.json> [things.json]
//! ```
//!
//! `scripts/closed-ways.py` writes both files and reads what is printed.
//! `ways.json`: a list of `{map, elevation, reference, closed, hexes,
//! openers: [{map, elevation, hex}]}`; `roots.json`: a list of `{map,
//! elevation, hex}`, where a journey can enter the layer. Printed, as JSON,
//! per way: how many hexes are reached only once it alone is open (`gained`,
//! as `[map, elevation, hex]`), whether everything is reached with every way
//! open, and which openers stand on or beside reached ground while the ways
//! are as at the start. Doors count as passable, also locked ones. A map with
//! a way on it that no journey reaches (a script takes the player there) is
//! entered at its own entrance; `by_script` names those. `exits_unreached`
//! lists the exit hexes of the maps with a way that are not reached even with
//! every way open. `things.json`, a list of `{map, elevation, hex,
//! reference}`: `things_unreached` names those no spot of which, nor a hex
//! beside one, is reached with every way open, `things_behind` those only
//! reached once a way opens; their maps are entered as those with a way are.
//! A way without `openers` is walked past and not reported by itself.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use map_builder::islands::engine_blocked;
use map_builder::read_layer;
use map_builder::walk::{HEXES, neighbours};
use serde_json::{Value, json};
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::{ByteSource, Fid, GameProfile, LocalPrototypeCatalog, MemoryDir};

/// A hex of the layer: map number, elevation, hex.
type At = (u32, u8, i32);

/// One elevation: free ground, and its exit grids.
struct Floor {
    free: Vec<bool>,
    exits: BTreeMap<i32, At>,
}

fn at(value: &Value, numbers: &BTreeMap<String, u32>) -> Option<At> {
    Some((
        *numbers.get(value["map"].as_str()?)?,
        value["elevation"].as_u64()? as u8,
        value["hex"].as_i64()? as i32,
    ))
}

fn read(path: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(path).expect("a readable file");
    serde_json::from_str(&text).expect("a JSON list")
}

/// Every hex reached from `roots` while the hexes of `shut` are closed.
fn reached(
    floors: &BTreeMap<(u32, u8), Floor>,
    roots: &[At],
    shut: &BTreeSet<At>,
) -> BTreeMap<(u32, u8), Vec<bool>> {
    let mut seen = BTreeMap::new();
    go_on(floors, &mut seen, roots, shut);
    seen
}

/// Goes on from `roots` over what is not `seen` yet.
fn go_on(
    floors: &BTreeMap<(u32, u8), Floor>,
    seen: &mut BTreeMap<(u32, u8), Vec<bool>>,
    roots: &[At],
    shut: &BTreeSet<At>,
) {
    let mut queue: VecDeque<At> = roots.iter().copied().collect();
    while let Some(here @ (map, e, hex)) = queue.pop_front() {
        let Some(floor) = floors.get(&(map, e)) else {
            continue;
        };
        let inside = (0..HEXES as i32).contains(&hex);
        if !inside || !floor.free[hex as usize] || shut.contains(&here) {
            continue;
        }
        let marks = seen.entry((map, e)).or_insert_with(|| vec![false; HEXES]);
        if std::mem::replace(&mut marks[hex as usize], true) {
            continue;
        }
        // An exit grid takes whoever steps on it away.
        match floor.exits.get(&hex) {
            Some(to) => queue.push_back(*to),
            None => queue.extend(neighbours(hex).map(|n| (map, e, n))),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, layer, ways, roots, things @ ..] = args.as_slice() else {
        eprintln!("usage: closed_ways <layer dir> <ways.json> <roots.json> [things.json]");
        std::process::exit(2);
    };
    let layer = read_layer(Path::new(layer)).expect("the layer");
    let files = layer.files();
    let tree = MemoryDir::new(files.iter().map(|(path, bytes)| {
        let bytes = ByteSource::new(bytes.clone()).expect("a file");
        (path.clone(), bytes)
    }))
    .expect("the files");
    let catalog = LocalPrototypeCatalog::for_game(&tree, GameProfile::Fallout2);
    let mut numbers: BTreeMap<String, u32> = BTreeMap::new();
    for map in &layer.manifest().maps {
        let stem = map.file.trim_end_matches(".map").to_owned();
        numbers.insert(stem, map.number);
    }
    let ways = read(ways);
    let mut hexes_of: Vec<BTreeSet<At>> = Vec::new();
    for way in &ways {
        let hexes = way["hexes"].as_array().into_iter().flatten();
        let map = way["map"].as_str().and_then(|m| numbers.get(m)).copied();
        let e = way["elevation"].as_u64().unwrap_or(0) as u8;
        hexes_of.push(
            hexes
                .filter_map(|h| Some((map?, e, h.as_i64()? as i32)))
                .collect(),
        );
    }
    let mut floors: BTreeMap<(u32, u8), Floor> = BTreeMap::new();
    let mut entrances: BTreeMap<u32, At> = BTreeMap::new();
    for (stem, number) in &numbers {
        let Some(bytes) = files.get(&format!("maps/{stem}.map")) else {
            continue;
        };
        let map = match MapFile::parse_for(bytes, &catalog, GameProfile::Fallout2) {
            Ok(map) => map,
            Err(error) => {
                eprintln!("{stem}: {error}");
                continue;
            }
        };
        let entry = &map.header;
        let start = (*number, entry.entry_elevation, entry.entry_hex);
        entrances.insert(*number, start);
        for (e, objects) in map.objects.elevations.iter().enumerate() {
            let e = e as u8;
            // The hexes of the ways themselves come from `ways.json`.
            let closed: BTreeSet<i32> = hexes_of
                .iter()
                .flatten()
                .filter(|(m, l, _)| (*m, *l) == (*number, e))
                .map(|(_, _, h)| *h)
                .collect();
            let door = |o: &vault_formats::map::MapObject| {
                matches!(
                    o.state,
                    ObjectState::Other {
                        detail: ObjectDetail::Door { .. },
                        ..
                    }
                )
            };
            let standing: Vec<_> = objects
                .iter()
                .filter(|o| !door(o) && Fid(o.art_id).category() != 1)
                .filter(|o| !o.hex.is_some_and(|h| closed.contains(&h)))
                .cloned()
                .collect();
            let free = engine_blocked(&standing).iter().map(|b| !b).collect();
            let mut exits = BTreeMap::new();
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
                    && let Some(from) = object.hex
                    && *to > 0
                {
                    exits.insert(from, (*to as u32, *elevation as u8, *hex));
                }
            }
            floors.insert((*number, e), Floor { free, exits });
        }
    }
    let mut roots: Vec<At> = read(roots).iter().filter_map(|r| at(r, &numbers)).collect();
    let shut_without = |open: Option<usize>| -> BTreeSet<At> {
        ways.iter()
            .enumerate()
            .filter(|(k, way)| way["closed"] == true && Some(*k) != open)
            .flat_map(|(k, _)| hexes_of[k].iter().copied())
            .collect()
    };
    let mut by_script = Vec::new();
    let mut every = reached(&floors, &roots, &BTreeSet::new());
    let things: Vec<(At, String)> = things
        .first()
        .map(|path| read(path))
        .unwrap_or_default()
        .iter()
        .filter_map(|t| Some((at(t, &numbers)?, t["reference"].as_str()?.to_owned())))
        .collect();
    let mut wanted: BTreeSet<u32> = things.iter().map(|((map, _, _), _)| *map).collect();
    wanted.extend(hexes_of.iter().flatten().map(|(map, _, _)| *map));
    for map in &wanted {
        let known = (0..3).any(|e| every.contains_key(&(*map, e)));
        if let (false, Some(entry)) = (known, entrances.get(map)) {
            roots.push(*entry);
            by_script.push(*map);
            go_on(&floors, &mut every, &[*entry], &BTreeSet::new());
        }
    }
    let start = reached(&floors, &roots, &shut_without(None));
    let has = |seen: &BTreeMap<(u32, u8), Vec<bool>>, (map, e, hex): At| {
        seen.get(&(map, e))
            .and_then(|marks| marks.get(hex as usize))
            .copied()
            .unwrap_or(false)
    };
    let names: BTreeMap<u32, &String> = numbers.iter().map(|(s, n)| (*n, s)).collect();
    let list = |seen: &BTreeMap<(u32, u8), Vec<bool>>, without: &BTreeSet<At>| -> Vec<Value> {
        let mut out = Vec::new();
        for ((map, e), marks) in seen {
            for (hex, _) in marks.iter().enumerate().filter(|(_, m)| **m) {
                let here = (*map, *e, hex as i32);
                if !has(&start, here) && !without.contains(&here) {
                    out.push(json!([names[map], e, hex]));
                }
            }
        }
        out
    };
    let mut out = Vec::new();
    for (k, way) in ways.iter().enumerate() {
        if way["openers"].is_null() {
            continue;
        }
        let open = reached(&floors, &roots, &shut_without(Some(k)));
        let openers: Vec<Value> = way["openers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| at(o, &numbers))
            .map(|(map, e, hex)| {
                let near = std::iter::once(hex).chain(neighbours(hex));
                json!(near.into_iter().any(|h| has(&start, (map, e, h))))
            })
            .collect();
        out.push(json!({
            "reference": way["reference"],
            "map": way["map"],
            "gained": list(&open, &hexes_of[k]),
            "openers_reached": openers,
        }));
    }
    let count =
        |seen: &BTreeMap<(u32, u8), Vec<bool>>| seen.values().flatten().filter(|m| **m).count();
    let watched: BTreeSet<u32> = hexes_of.iter().flatten().map(|(m, _, _)| *m).collect();
    let exits_unreached: Vec<Value> = floors
        .iter()
        .filter(|((map, _), _)| watched.contains(map))
        .flat_map(|((map, e), floor)| floor.exits.keys().map(move |hex| (*map, *e, *hex)))
        .filter(|exit| !has(&every, *exit))
        .map(|(map, e, hex)| json!([names[&map], e, hex]))
        .collect();
    let missed = |seen: &BTreeMap<(u32, u8), Vec<bool>>| -> BTreeSet<&String> {
        let near = |(map, e, hex): At| {
            let mut around = std::iter::once(hex).chain(neighbours(hex));
            around.any(|h| has(seen, (map, e, h)))
        };
        let reached: BTreeSet<&String> = things
            .iter()
            .filter(|(at, _)| near(*at))
            .map(|(_, name)| name)
            .collect();
        let all = things.iter().map(|(_, name)| name);
        all.filter(|name| !reached.contains(name)).collect()
    };
    let things_unreached = missed(&every);
    let mut things_behind = missed(&start);
    things_behind.retain(|name| !things_unreached.contains(name));
    let report = json!({
        "things_unreached": things_unreached,
        "things_behind": things_behind,
        "exits_unreached": exits_unreached,
        "by_script": by_script.iter().map(|m| names[m]).collect::<Vec<_>>(),
        "ways": out,
        "reached_at_the_start": count(&start),
        "reached_with_every_way_open": count(&every),
        "only_with_ways_open": list(&every, &hexes_of.iter().flatten().copied().collect()),
    });
    println!("{report}");
}
