//! Load-order probe: for each plugin of a list, its master list, its
//! records by type split into its own new forms and its overrides of a
//! master's forms, its worldspaces, its interior cells, its map markers by
//! worldspace and its quests. It prints tallies, editor ids and display
//! names only, and it writes nothing.
//!
//! ```text
//! cargo run -p fnv-esm --example load_order -- <plugin.esm>...
//! ```

use std::collections::BTreeMap;

use fnv_esm::strings::decode_zstring;
use fnv_esm::*;

#[derive(Default)]
struct Counts {
    own: u64,
    overrides: u64,
}

fn sub(record: &RecordRef<'_>, sig: &[u8; 4]) -> Option<String> {
    let data = record.data().ok()?;
    for s in data.subrecords() {
        let s = s.ok()?;
        if &s.sig.0 == sig {
            return Some(decode_zstring(s.data));
        }
    }
    None
}

fn has(record: &RecordRef<'_>, sig: &[u8; 4]) -> bool {
    let Ok(data) = record.data() else {
        return false;
    };
    data.subrecords()
        .filter_map(Result::ok)
        .any(|s| &s.sig.0 == sig)
}

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read plugin");
        let plugin = Plugin::parse(&bytes).expect("plugin");
        let masters = plugin.header().masters.clone();
        let own_index = masters.len() as u8;
        println!("== {path}");
        println!("masters: {masters:?}");
        let mut by_sig: BTreeMap<String, Counts> = BTreeMap::new();
        let mut worlds: Vec<String> = Vec::new();
        let mut world_names: BTreeMap<FormId, String> = BTreeMap::new();
        let mut interiors_own = 0u64;
        let mut interiors_override = 0u64;
        let mut interior_ids: Vec<String> = Vec::new();
        let mut markers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut quests: Vec<String> = Vec::new();
        let mut walker = plugin.walk();
        while let Some(event) = walker.next_event().expect("walk") {
            let Event::Record(record) = event else {
                continue;
            };
            let own = record.form_id().master_index() >= own_index;
            let c = by_sig.entry(record.sig().to_string()).or_default();
            if own {
                c.own += 1;
            } else {
                c.overrides += 1;
            }
            match &record.sig().0 {
                b"WRLD" => {
                    let edid = sub(&record, b"EDID").unwrap_or_default();
                    world_names.insert(record.form_id(), edid.clone());
                    worlds.push(format!(
                        "{edid} ({}{})",
                        if own { "new" } else { "override" },
                        sub(&record, b"FULL")
                            .map(|n| format!(", \"{n}\""))
                            .unwrap_or_default()
                    ));
                }
                b"CELL" if walker.context().worldspace().is_none() => {
                    if own {
                        interiors_own += 1;
                        if let Some(e) = sub(&record, b"EDID") {
                            interior_ids.push(e);
                        }
                    } else {
                        interiors_override += 1;
                    }
                }
                b"REFR" if has(&record, b"XMRK") => {
                    let world = walker
                        .context()
                        .worldspace()
                        .map(|w| {
                            world_names
                                .get(&w)
                                .cloned()
                                .unwrap_or_else(|| w.to_string())
                        })
                        .unwrap_or_else(|| "(interior)".to_owned());
                    let name = sub(&record, b"FULL").unwrap_or_default();
                    let edid = sub(&record, b"EDID").unwrap_or_default();
                    markers.entry(world).or_default().push(format!(
                        "{edid} \"{name}\"{}",
                        if own { "" } else { " (override)" }
                    ));
                }
                b"QUST" => {
                    quests.push(format!(
                        "{} \"{}\"{}",
                        sub(&record, b"EDID").unwrap_or_default(),
                        sub(&record, b"FULL").unwrap_or_default(),
                        if own { "" } else { " (override)" }
                    ));
                }
                _ => {}
            }
        }
        let total_own: u64 = by_sig.values().map(|c| c.own).sum();
        let total_over: u64 = by_sig.values().map(|c| c.overrides).sum();
        println!("records: {total_own} new, {total_over} overrides");
        let rows: Vec<String> = by_sig
            .iter()
            .map(|(s, c)| format!("{s} {}/{}", c.own, c.overrides))
            .collect();
        println!("by type (new/override): {}", rows.join(", "));
        println!("worldspaces: {}", worlds.join("; "));
        println!("interior cells: {interiors_own} new, {interiors_override} overrides");
        interior_ids.sort();
        println!("new interiors: {}", interior_ids.join(", "));
        for (world, list) in &markers {
            println!("markers in {world} ({}): {}", list.len(), list.join("; "));
        }
        println!("quests ({}): {}", quests.len(), quests.join("; "));
    }
}
