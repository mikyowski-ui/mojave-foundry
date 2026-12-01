//! `lookup_name`s on `data/maps.txt` records (SPEC-018 §4.2): the names
//! `city.txt` entrances use to reach a map, and the labels the town map
//! draws for them (SPEC-019 §3.13).
//!
//! [`set_lookup_names`] edits a table in place: a record that already has a
//! `lookup_name` gets that one value replaced; one without gets a line
//! `lookup_name=<name>` straight after its first header. Nothing else
//! changes, byte for byte. Each name set here must be unique (case folded)
//! across the whole table, because a name resolves to the lowest record
//! that has it; [`unique_lookup_names`] makes wanted names unique first.
//! The result is read back through the engine's `MapsTable::parse`.

use crate::EmitError;
use crate::city::{lookup_name_ok, replace_value};
use std::collections::{BTreeMap, BTreeSet};
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::fallout2::text::{Diagnostics, SectionedText};

fn bad(message: impl Into<String>) -> EmitError {
    EmitError::Append(format!("maps.txt: {}", message.into()))
}

fn parse(bytes: &[u8]) -> Result<(MapsTable, Diagnostics), EmitError> {
    let mut notes = Diagnostics::default();
    let table = MapsTable::parse(bytes, &mut notes).map_err(|e| bad(e.to_string()))?;
    Ok((table, notes))
}

/// `wanted` (record number to name) made unique: a name that another
/// record of `maps_txt` already has (case folded), or that an earlier
/// entry of `wanted` (in record order) took, gets ` 2`, ` 3` and so on,
/// cut so the whole stays within 64 bytes. Refused: a name that is not a
/// plain lookup name, and a record the table lacks.
pub fn unique_lookup_names(
    maps_txt: &[u8],
    wanted: &BTreeMap<u32, String>,
) -> Result<BTreeMap<u32, String>, EmitError> {
    let (table, _) = parse(maps_txt)?;
    let mut taken: BTreeSet<String> = table
        .records()
        .filter(|r| !wanted.contains_key(&r.number))
        .filter_map(|r| r.lookup_name.as_ref().map(|n| n.to_ascii_lowercase()))
        .collect();
    let mut out = BTreeMap::new();
    for (number, name) in wanted {
        if table.get(*number as i32).is_none() {
            return Err(bad(format!("no record {number}")));
        }
        if !lookup_name_ok(name) {
            return Err(bad(format!("{name:?} is not a lookup name")));
        }
        let mut candidate = name.clone();
        let mut k = 2u32;
        while taken.contains(&candidate.to_ascii_lowercase()) {
            let suffix = format!(" {k}");
            let keep = 64 - suffix.len();
            let mut head = name.clone();
            head.truncate(keep.min(head.len()));
            candidate = format!("{}{suffix}", head.trim_end());
            k += 1;
        }
        taken.insert(candidate.to_ascii_lowercase());
        out.insert(*number, candidate);
    }
    Ok(out)
}

/// `maps_txt` with record `number`'s `lookup_name` set to `name`, for each
/// entry of `names` (see the module notes). Refused: a record the table
/// lacks, a name that is not a plain lookup name, and a name another
/// record would still share (case folded).
pub fn set_lookup_names(
    maps_txt: &[u8],
    names: &BTreeMap<u32, String>,
) -> Result<Vec<u8>, EmitError> {
    let (table, base_notes) = parse(maps_txt)?;
    let mut folded: BTreeMap<String, u32> = BTreeMap::new();
    for (number, name) in names {
        if !lookup_name_ok(name) {
            return Err(bad(format!("{name:?} is not a lookup name")));
        }
        if table.get(*number as i32).is_none() {
            return Err(bad(format!("no record {number}")));
        }
        if let Some(other) = folded.insert(name.to_ascii_lowercase(), *number) {
            return Err(bad(format!(
                "records {other} and {number} would both be {name:?}"
            )));
        }
    }
    for record in table.records() {
        if names.contains_key(&record.number) {
            continue;
        }
        if let Some(own) = &record.lookup_name
            && let Some(ours) = folded.get(&own.to_ascii_lowercase())
        {
            return Err(bad(format!(
                "record {} already has lookup_name {own:?}, wanted for record {ours}",
                record.number
            )));
        }
    }
    let sections = SectionedText::parse("data/maps.txt", maps_txt, &mut Diagnostics::default())
        .map_err(|e| bad(e.to_string()))?;
    // Line index -> replacement, or a line to insert after it.
    let mut replace: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut insert: BTreeMap<usize, String> = BTreeMap::new();
    let mut lines: Vec<&[u8]> = maps_txt.split_inclusive(|b| *b == b'\n').collect();
    if lines.is_empty() {
        lines.push(&[]);
    }
    let crlf = maps_txt.windows(2).any(|w| w == b"\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    for (number, section) in sections.numbered("map") {
        let Some(name) = names.get(&number) else {
            continue;
        };
        match section.get("lookup_name") {
            Some(value) => {
                let index = value.line - 1;
                let edited = replace_value(lines[index], name.as_bytes())
                    .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
                replace.insert(index, edited);
            }
            None => {
                // The header's own line end (the file's for an unended one).
                let header = lines[section.line - 1];
                let end = if header.ends_with(b"\r\n") {
                    "\r\n"
                } else if header.ends_with(b"\n") {
                    "\n"
                } else {
                    eol
                };
                insert.insert(section.line - 1, format!("lookup_name={name}{end}"));
            }
        }
    }
    let mut out = Vec::with_capacity(maps_txt.len() + 32 * names.len());
    for (index, line) in lines.iter().enumerate() {
        match replace.get(&index) {
            Some(edited) => out.extend_from_slice(edited),
            None => out.extend_from_slice(line),
        }
        if let Some(added) = insert.get(&index) {
            if !out.ends_with(b"\n") {
                out.extend_from_slice(eol.as_bytes());
            }
            out.extend_from_slice(added.as_bytes());
        }
    }
    let (read, notes) = parse(&out)?;
    for (number, name) in names {
        let record = read
            .get(*number as i32)
            .ok_or_else(|| bad(format!("record {number} is gone after the edit")))?;
        if record.lookup_name.as_deref() != Some(name.as_str())
            || read.by_lookup_name(name) != Some(*number)
        {
            return Err(bad(format!(
                "record {number} does not read back with lookup_name {name:?}"
            )));
        }
    }
    let messages = |n: &Diagnostics| {
        let mut m: Vec<String> = n.0.iter().map(|d| d.message.clone()).collect();
        m.sort();
        m
    };
    if messages(&base_notes) != messages(&notes) {
        return Err(bad("the edit adds a diagnostic"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPS: &str = "[Map 000]\nmap_name=artemple\nlookup_name=Temple ; the start\n\n\
        [Map 1]\nmap_name=arcaves\n\n\
        [Map 002]\r\nmap_name=hubgate\r\n\r\n\
        [Map 003]\nmap_name=hubbar";

    fn names(pairs: &[(u32, &str)]) -> BTreeMap<u32, String> {
        pairs.iter().map(|(n, s)| (*n, (*s).to_owned())).collect()
    }

    #[test]
    fn names_are_inserted_or_replaced_and_nothing_else_moves() {
        let out = set_lookup_names(
            MAPS.as_bytes(),
            &names(&[(0, "Old Temple"), (1, "Caves"), (2, "Gate"), (3, "Bar")]),
        )
        .unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert_eq!(
            text,
            "[Map 000]\nmap_name=artemple\nlookup_name=Old Temple ; the start\n\n\
             [Map 1]\nlookup_name=Caves\nmap_name=arcaves\n\n\
             [Map 002]\r\nlookup_name=Gate\r\nmap_name=hubgate\r\n\r\n\
             [Map 003]\nlookup_name=Bar\nmap_name=hubbar"
        );
        let (table, _) = parse(&out).unwrap();
        assert_eq!(table.by_lookup_name("gate"), Some(2));
        assert_eq!(table.by_lookup_name("BAR"), Some(3));
    }

    #[test]
    fn shared_names_are_refused_and_made_unique() {
        let error = set_lookup_names(MAPS.as_bytes(), &names(&[(2, "temple")])).unwrap_err();
        assert!(error.to_string().contains("already has"), "{error}");
        let error =
            set_lookup_names(MAPS.as_bytes(), &names(&[(2, "Gate"), (3, "GATE")])).unwrap_err();
        assert!(error.to_string().contains("both"), "{error}");
        let unique = unique_lookup_names(
            MAPS.as_bytes(),
            &names(&[(1, "Temple"), (2, "Gate"), (3, "gate")]),
        )
        .unwrap();
        assert_eq!(
            unique,
            names(&[(1, "Temple 2"), (2, "Gate"), (3, "gate 2")])
        );
        let out = set_lookup_names(MAPS.as_bytes(), &unique).unwrap();
        let (table, _) = parse(&out).unwrap();
        assert_eq!(table.by_lookup_name("temple"), Some(0));
        assert_eq!(table.by_lookup_name("Temple 2"), Some(1));
        let long = "x".repeat(64);
        let unique =
            unique_lookup_names(MAPS.as_bytes(), &names(&[(2, &long), (3, &long)])).unwrap();
        assert_eq!(unique[&3].len(), 64);
        assert!(unique[&3].ends_with(" 2"));
    }

    #[test]
    fn bad_names_and_records_are_refused() {
        for name in ["", "a,b", "a=b", "(x)", "semi;", " pad", "caf\u{e9}"] {
            assert!(set_lookup_names(MAPS.as_bytes(), &names(&[(2, name)])).is_err());
        }
        assert!(set_lookup_names(MAPS.as_bytes(), &names(&[(9, "Nine")])).is_err());
        assert!(unique_lookup_names(MAPS.as_bytes(), &names(&[(9, "Nine")])).is_err());
    }
}
