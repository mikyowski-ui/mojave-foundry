//! `data/worldmap.txt` for a whole-world layer: the base game's table with
//! every random encounter turned off (SPEC-018 §4.4) and no walk mask.
//!
//! A subtile's encounter chance is a frequency name, and every frequency
//! name is a `[Data]` key with a percentage (the six defaults `Forced`,
//! `Frequent`, `Common`, `Uncommon`, `Rare` and `None` exist without a key;
//! a key of the same name replaces one). [`without_encounters`] sets every
//! percentage key of `[Data]` to `0%` and adds a `0%` key for each default
//! name the file lacks, straight after the `[Data]` header (a `[Data]`
//! section is added at the top when there is none). Every tile's
//! `walk_mask_name` is emptied (the key and its line stay): a tile's walk
//! mask blocks the base game's coastline and ocean, which mean nothing to a
//! converted world whose areas are projected by their own coordinates; an
//! area projected onto the base ocean could never be reached (Smith
//! Casey's Garage and Tranquility Lane on the Fallout 3 world, 2026-12-05).
//! Nothing else changes, byte for byte: the tiles, the terrains and the
//! world's size stay. The result is read back through the engine's parser:
//! every frequency is 0, so every subtile's three chances are 0, no tile
//! has a walk mask, and the parser has no diagnostic the base file lacks.

use std::collections::BTreeSet;

use crate::EmitError;
use crate::city::replace_value;
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::fallout2::text::{self, Diagnostics, SectionedText};
use vault_formats::fallout2::worldmap::WorldmapTable;

/// The layer path of the world map table.
pub const WORLDMAP_PATH: &str = "data/worldmap.txt";

/// The default frequency names other than `None`.
const DEFAULT_NAMES: [&str; 5] = ["Forced", "Frequent", "Common", "Uncommon", "Rare"];

fn bad(message: impl Into<String>) -> EmitError {
    EmitError::Append(format!("worldmap.txt: {}", message.into()))
}

/// What [`without_encounters`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quiet {
    pub bytes: Vec<u8>,
    /// Frequency names set to 0 (the base file's keys and the added ones).
    pub names: Vec<String>,
    /// The tiles whose walk mask was emptied, by number.
    pub unmasked: Vec<u32>,
}

/// The base table with every random encounter off (module notes);
/// `maps_txt` is the layer's `data/maps.txt`, which the parser reads the
/// encounter maps against.
///
/// # Errors
///
/// When the base file or the result does not parse, or the result still
/// gives some subtile a chance or has a diagnostic the base lacks.
pub fn without_encounters(base: &[u8], maps_txt: &[u8]) -> Result<Quiet, EmitError> {
    let sections = SectionedText::parse(WORLDMAP_PATH, base, &mut Diagnostics::default())
        .map_err(|e| bad(e.to_string()))?;
    let mut lines: Vec<&[u8]> = base.split_inclusive(|b| *b == b'\n').collect();
    if lines.is_empty() {
        lines.push(&[]);
    }
    let crlf = base.windows(2).any(|w| w == b"\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut edits: std::collections::BTreeMap<usize, Vec<u8>> = Default::default();
    let mut names: Vec<String> = Vec::new();
    let mut present: BTreeSet<String> = BTreeSet::new();
    let data = sections.section("data");
    if let Some(data) = data {
        for (key, value) in data.pairs() {
            if key == "terrain_types" || text::percent(&value.text).is_none() {
                continue;
            }
            present.insert(key.to_owned());
            let index = value.line - 1;
            let line = lines
                .get(index)
                .ok_or_else(|| bad(format!("line {} is past the file", value.line)))?;
            let edited = replace_value(line, b"0%")
                .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
            edits.insert(index, edited);
            names.push(key.to_owned());
        }
    }
    let mut unmasked: Vec<u32> = Vec::new();
    for (number, tile) in sections.numbered("tile") {
        for (key, value) in tile.pairs() {
            if key != "walk_mask_name" || value.text.trim().is_empty() {
                continue;
            }
            let index = value.line - 1;
            let line = lines
                .get(index)
                .ok_or_else(|| bad(format!("line {} is past the file", value.line)))?;
            let edited = replace_value(line, b"")
                .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
            edits.insert(index, edited);
            unmasked.push(number);
        }
    }
    let added: Vec<String> = DEFAULT_NAMES
        .iter()
        .filter(|n| !present.contains(&n.to_ascii_lowercase()))
        .map(|n| format!("{n}=0%{eol}"))
        .collect();
    names.extend(
        DEFAULT_NAMES
            .iter()
            .filter(|n| !present.contains(&n.to_ascii_lowercase()))
            .map(|n| n.to_ascii_lowercase()),
    );
    let mut out = Vec::with_capacity(base.len() + 64);
    if data.is_none() {
        out.extend_from_slice(format!("[Data]{eol}").as_bytes());
        for line in &added {
            out.extend_from_slice(line.as_bytes());
        }
    }
    let header = data.map(|d| d.line - 1);
    for (index, line) in lines.iter().enumerate() {
        match edits.get(&index) {
            Some(edited) => out.extend_from_slice(edited),
            None => out.extend_from_slice(line),
        }
        if Some(index) == header {
            if !line.ends_with(b"\n") {
                out.extend_from_slice(eol.as_bytes());
            }
            for added_line in &added {
                out.extend_from_slice(added_line.as_bytes());
            }
        }
    }
    // Read back.
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(maps_txt, &mut notes).map_err(|e| bad(e.to_string()))?;
    let mut base_notes = Diagnostics::default();
    let before = WorldmapTable::parse(base, &maps, &mut base_notes)
        .map_err(|e| bad(format!("the base file: {e}")))?;
    let mut out_notes = Diagnostics::default();
    let after = WorldmapTable::parse(&out, &maps, &mut out_notes)
        .map_err(|e| bad(format!("the written file: {e}")))?;
    if before.world_size() != after.world_size() {
        return Err(bad("the world's size changed"));
    }
    if let Some(tile) = after.tiles.iter().position(|t| t.walk_mask.is_some()) {
        return Err(bad(format!("tile {tile} still has a walk mask")));
    }
    if let Some((name, p)) = after.frequencies.iter().find(|(_, p)| **p != 0) {
        return Err(bad(format!("frequency {name} is still {p}%")));
    }
    let [columns, rows] = after.grid();
    for c in 0..columns {
        for r in 0..rows {
            if after.subtile([c, r]).frequency != [0, 0, 0] {
                return Err(bad(format!("subtile ({c}, {r}) still has a chance")));
            }
        }
    }
    // Diagnostics compared without their line numbers: the added keys
    // move every later line down.
    let unlined = |d: String| -> String {
        match d.split_once(" line ") {
            Some((_, rest)) => rest
                .split_once(": ")
                .map_or(rest.to_owned(), |(_, m)| m.to_owned()),
            None => d,
        }
    };
    let old: Vec<String> = base_notes
        .0
        .iter()
        .map(|d| unlined(d.to_string()))
        .collect();
    if let Some(new) = out_notes
        .0
        .iter()
        .map(|d| unlined(d.to_string()))
        .find(|d| !old.contains(d))
    {
        return Err(bad(format!("the written file has a new diagnostic: {new}")));
    }
    Ok(Quiet {
        bytes: out,
        names,
        unmasked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPS: &str = "[Map 000]\nmap_name=desert1\nlookup_name=Desert Encounter 1\n";

    fn base(data: &str) -> String {
        format!(
            "; synthetic\n{data}\
             [Tile Data]\nnum_horizontal_tiles=1\n\n\
             [Tile 0]\nart_idx=0\nwalk_mask_name=wrldmp00 ; coast\n\
             0_0=Desert, No_Fill, Frequent, Common, Rare\n\
             1_0=Mountain, Fill_W, Forced, Uncommon, Spooky\n"
        )
    }

    #[test]
    fn every_chance_is_zero_and_nothing_else_moves() {
        let text = base(
            "[Data]\nterrain_types=Desert:1, Mountain:2\nFrequent=40%\nSpooky = 75% ; own\n\n",
        );
        let out = without_encounters(text.as_bytes(), MAPS.as_bytes()).unwrap();
        let written = String::from_utf8(out.bytes.clone()).unwrap();
        assert!(written.contains("Frequent=0%\n"));
        assert!(
            written.contains("Spooky = 0% ; own\n"),
            "comment and spacing kept"
        );
        assert!(
            written.contains("[Data]\nForced=0%\nCommon=0%\nUncommon=0%\nRare=0%\nterrain_types")
        );
        assert!(written.ends_with("1_0=Mountain, Fill_W, Forced, Uncommon, Spooky\n"));
        assert!(
            written.contains("walk_mask_name= ; coast\n"),
            "the walk mask emptied, its line kept"
        );
        assert_eq!(out.unmasked, vec![0]);
        let mut notes = Diagnostics::default();
        let maps = MapsTable::parse(MAPS.as_bytes(), &mut notes).unwrap();
        let table = WorldmapTable::parse(&out.bytes, &maps, &mut notes).unwrap();
        assert_eq!(table.subtile([0, 0]).frequency, [0, 0, 0]);
        assert_eq!(table.subtile([1, 0]).frequency, [0, 0, 0]);
        assert!(table.tiles.iter().all(|t| t.walk_mask.is_none()));
        assert_eq!(
            out,
            without_encounters(text.as_bytes(), MAPS.as_bytes()).unwrap()
        );
    }

    #[test]
    fn a_file_without_data_gets_one() {
        let text = base("");
        let out = without_encounters(text.as_bytes(), MAPS.as_bytes()).unwrap();
        let written = String::from_utf8(out.bytes).unwrap();
        assert!(written.starts_with("[Data]\nForced=0%\nFrequent=0%\n"));
        assert!(written.ends_with(&text.replace("wrldmp00 ", " ")));
    }
}
