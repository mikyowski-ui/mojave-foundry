//! Lists the exit grids the engine's own way leads over although there is a
//! way round (contracts 14.110).
//!
//! ```text
//! cargo run --release -p map-builder --example exits_in_the_way -- \
//!     <out>/mods/mojave <things.tsv>
//! ```
//!
//! `things.tsv`, a line each: map, elevation, hex, reference and kind (the
//! source's record type) of what can be used, picked up or spoken to. From
//! every hex somebody arrives on (the map's entrance and where the exits of
//! all maps lead) and from every thing used where it stands, the engine's way
//! ([`map_builder::route`]) to each thing in view is walked. Printed, a line
//! per way that steps on an exit of something else: map, elevation, start,
//! whether somebody arrives there (1 or 0), reference, hex, the first grid
//! stepped on, the map, elevation and hex it leads to, whether the way still
//! runs over an exit once every exit has given up hexes, whether it does once
//! the rest has stepped aside too ([`map_builder::route::off_the_ways`]; what
//! only the builder knows, such as a door's own exit, is guessed from the
//! distance), and whether there is a way round then. On the error output, a
//! line per exit: same, smaller or aside, map, elevation, where it
//! leads, its hexes before and after.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use map_builder::islands::{components, engine_blocked, on_border};
use map_builder::read_layer;
use map_builder::route::{in_view, off_the_ways, walk_to};
use map_builder::walk::{neighbours, reachable};
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::{ByteSource, Fid, GameProfile, LocalPrototypeCatalog, MemoryDir};

/// A hex of the layer: map number, elevation, hex.
type At = (u32, u8, i32);

/// One elevation: free ground, and its exit grids with where they lead.
struct Floor {
    free: Vec<bool>,
    exits: BTreeMap<i32, At>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, layer, things] = args.as_slice() else {
        eprintln!("usage: exits_in_the_way <layer dir> <things.tsv>");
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
    let numbers: BTreeMap<String, u32> = layer
        .manifest()
        .maps
        .iter()
        .map(|map| (map.file.trim_end_matches(".map").to_owned(), map.number))
        .collect();
    let mut floors: BTreeMap<(u32, u8), Floor> = BTreeMap::new();
    let mut arrivals: BTreeMap<(u32, u8), BTreeSet<i32>> = BTreeMap::new();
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
        arrivals
            .entry((*number, entry.entry_elevation))
            .or_default()
            .insert(entry.entry_hex);
        for (e, objects) in map.objects.elevations.iter().enumerate() {
            // People move and doors open: neither parts the ground.
            let standing: Vec<_> = objects
                .iter()
                .filter(|o| {
                    let door = matches!(
                        o.state,
                        ObjectState::Other {
                            detail: ObjectDetail::Door { .. },
                            ..
                        }
                    );
                    !door && Fid(o.art_id).category() != 1
                })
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
                {
                    let to = (u32::try_from(*to).unwrap_or(0), *elevation as u8, *hex);
                    exits.insert(from, to);
                    if to.0 > 0 {
                        arrivals.entry((to.0, to.1)).or_default().insert(to.2);
                    }
                }
            }
            floors.insert((*number, e as u8), Floor { free, exits });
        }
    }
    let text = std::fs::read_to_string(things).expect("a readable file");
    let mut on: BTreeMap<(u32, u8), Vec<Thing>> = BTreeMap::new();
    for line in text.lines() {
        let row: Vec<&str> = line.split('\t').collect();
        let [map, e, hex, reference, kind] = row.as_slice() else {
            continue;
        };
        if let (Some(map), Ok(e), Ok(hex)) = (numbers.get(*map), e.parse(), hex.parse()) {
            on.entry((*map, e)).or_default().push(Thing {
                hex,
                reference: (*reference).to_owned(),
                door: *kind == "DOOR",
                used: matches!(
                    *kind,
                    "DOOR" | "ACTI" | "TERM" | "CONT" | "NPC_" | "CREA" | "TACT"
                ),
            });
        }
    }
    let names: BTreeMap<u32, &str> = numbers.iter().map(|(s, n)| (*n, s.as_str())).collect();
    let (mut walks, mut before, mut after) = (0usize, 0usize, 0usize);
    for (at, floor) in &floors {
        if floor.exits.is_empty() {
            continue;
        }
        let free = |h: i32| floor.free.get(h as usize).copied().unwrap_or(false);
        let exits = patches(&floor.exits);
        let here = on.get(at).map_or(&[][..], Vec::as_slice);
        // The exits each thing is the door of.
        let own = |thing: &Thing| -> BTreeSet<usize> {
            let near = |p: &Vec<i32>| p.iter().any(|h| steps(*h, thing.hex) <= 2);
            let all = exits.iter().enumerate();
            all.filter(|(_, p)| thing.door && near(p))
                .map(|(k, _)| k)
                .collect()
        };
        let mut starts: Vec<(i32, bool)> = Vec::new();
        starts.extend(arrivals.get(at).into_iter().flatten().map(|h| (*h, true)));
        starts.extend(here.iter().filter(|t| t.used).map(|t| (t.hex, false)));
        starts.sort_unstable();
        starts.dedup_by_key(|s| s.0);
        let mut ways: Vec<(i32, bool, &Thing, Vec<i32>)> = Vec::new();
        let mut crossed: BTreeMap<i32, usize> = BTreeMap::new();
        for (from, arrival) in &starts {
            for thing in here.iter().filter(|t| in_view(*from, t.hex)) {
                walks += 1;
                let Some(way) = walk_to(*from, thing.hex, free) else {
                    continue;
                };
                let own = own(thing);
                // As the builder weighs them.
                let weight = if *arrival { 100 } else { 1 };
                for h in way.iter().filter(|h| !floor.exits.contains_key(h)) {
                    *crossed.entry(*h).or_default() += weight;
                }
                let over: Vec<i32> = way
                    .into_iter()
                    .filter(|h| {
                        exits
                            .iter()
                            .enumerate()
                            .any(|(k, p)| p.contains(h) && !own.contains(&k))
                    })
                    .collect();
                if over.is_empty() {
                    continue;
                }
                for h in &over {
                    *crossed.entry(*h).or_default() += weight;
                }
                ways.push((*from, *arrival, thing, over));
            }
        }
        let comps = components(free);
        let settled = |may: &dyn Fn(&[i32], i32) -> bool| -> BTreeSet<i32> {
            let one = |p: &Vec<i32>| off_the_ways(p, &crossed, |h| comps.of(h), |h| may(p, h));
            exits.iter().flat_map(one).collect()
        };
        let mut held: BTreeSet<i32> = floor.exits.keys().copied().collect();
        held.extend(here.iter().map(|t| t.hex));
        let come: Vec<i32> = arrivals.get(at).into_iter().flatten().copied().collect();
        held.extend(&come);
        let shrunk = settled(&|_, _| false);
        let kept = settled(&|p, h| {
            let new =
                |a: &i32| neighbours(*a).any(|n| n == h) && !neighbours(*a).any(|n| p.contains(&n));
            !on_border(h) && !held.contains(&h) && !come.iter().any(new)
        });
        before += ways.len();
        for patch in &exits {
            let to = floor.exits[&patch[0]];
            let one = |p: &Vec<i32>, may: &dyn Fn(i32) -> bool| {
                off_the_ways(p, &crossed, |h| comps.of(h), may)
            };
            let small = one(patch, &|_| false);
            let last: Vec<i32> = kept
                .iter()
                .copied()
                .filter(|h| patch.contains(h) || patch.iter().any(|p| steps(*p, *h) <= 1))
                .collect();
            let aside = !last.iter().any(|h| patch.contains(h));
            let (how, last) = match (aside, small.len() < patch.len()) {
                (true, _) => ("aside", &last),
                (false, true) => ("smaller", &small),
                (false, false) => ("same", patch),
            };
            let list = |hexes: &[i32]| {
                let names: Vec<String> = hexes.iter().map(i32::to_string).collect();
                names.join(",")
            };
            eprintln!(
                "exit\t{how}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                names[&at.0],
                at.1,
                names.get(&to.0).unwrap_or(&"-"),
                to.1,
                to.2,
                list(patch),
                list(last)
            );
        }
        let mut round: BTreeMap<i32, Vec<bool>> = BTreeMap::new();
        for (from, arrival, thing, over) in &ways {
            let still = over.iter().any(|h| kept.contains(h));
            let still_shrunk = over.iter().any(|h| shrunk.contains(h));
            after += usize::from(still);
            let around = round
                .entry(*from)
                .or_insert_with(|| reachable(*from, |h| free(h) && !kept.contains(&h)));
            let around = neighbours(thing.hex).any(|h| around[h as usize]);
            let to = floor.exits[&over[0]];
            println!(
                "{}\t{}\t{from}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                names[&at.0],
                at.1,
                u8::from(*arrival),
                thing.reference,
                thing.hex,
                over[0],
                names.get(&to.0).unwrap_or(&"-"),
                to.1,
                to.2,
                u8::from(still_shrunk),
                u8::from(still),
                u8::from(around)
            );
        }
    }
    eprintln!("{walks} ways, {before} over an exit, {after} still with the exits settled");
}

/// Something to use, pick up or speak to.
struct Thing {
    hex: i32,
    reference: String,
    door: bool,
    /// Used where it stands: a way to the next thing starts beside it.
    used: bool,
}

fn steps(a: i32, b: i32) -> i32 {
    vault_formats::HexGrid::lattice_distance(a, b).unwrap_or(i32::MAX)
}

/// The exit grids that lead to the same place and stand together.
fn patches(exits: &BTreeMap<i32, At>) -> Vec<Vec<i32>> {
    let mut left: BTreeSet<i32> = exits.keys().copied().collect();
    let mut out = Vec::new();
    while let Some(first) = left.pop_first() {
        let (mut patch, mut k) = (vec![first], 0);
        while k < patch.len() {
            for n in neighbours(patch[k]) {
                if exits.get(&n) == Some(&exits[&first]) && left.remove(&n) {
                    patch.push(n);
                }
            }
            k += 1;
        }
        out.push(patch);
    }
    out
}
