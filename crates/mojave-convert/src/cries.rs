//! What creatures and people cry in the second set of sounds (contracts
//! 14.219): the names a critter's figure asks for (SPEC-010 3.8), found from
//! the built world, and the source's sounds for them.
//!
//! The engine names a cry by the figure alone and has one file for a name,
//! so a figure cries as the record most of its placed critters have.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use mir::{FormKey, GameVariant};

use crate::catalogue::{Source, u32_at};
use crate::config::ConvertError;

fn fail(reason: impl std::fmt::Display) -> ConvertError {
    ConvertError::stage("source sounds", reason.to_string())
}

/// How much quieter creatures' cries become, as a share of 65,536, and how
/// much their idle sounds: the median of the loudest 50 ms against Fallout
/// 2's own creatures (11.3 and 15.7 dB in Fallout 3, 9.8 and 15.6 dB in New
/// Vegas).
pub(crate) fn gains(game: GameVariant) -> (i64, i64) {
    match game {
        GameVariant::Fallout3 => (17_820, 10_758),
        GameVariant::FalloutNewVegas => (21_203, 10_920),
    }
}

/// Template flag "use model and animation": whose sounds a creature has.
const MODEL: u16 = 0x40;

/// The kind of sound in a creature's record (`CSDT`), the endings of the
/// names that play it, the first file under the first and the next one under
/// the next, and whether it is the idle sound.
pub(crate) const CREATURE: [(u32, &[&str], bool); 4] = [
    (4, &["aa"], true),
    (6, &["aq", "ar"], false),
    (7, &["ao", "ap"], false),
    (8, &["za", "zb"], false),
];

/// The same for people: the topic in the voice file's name.
pub(crate) const PEOPLE: [(&str, &[&str]); 2] = [("hit", &["ao", "ap"]), ("death", &["za", "zb"])];

/// Each figure of the world made from the source and the record most of its
/// critters have. Empty for a build without figures of its own.
pub(crate) fn figures(out: &Path) -> Result<BTreeMap<String, FormKey>, ConvertError> {
    let layer = out.join("mods/mojave");
    let list = layer.join("art/critters/critters.lst");
    let Ok(list) = std::fs::read(&list) else {
        return Ok(BTreeMap::new());
    };
    if out.join("logic-only.txt").exists() {
        return Ok(BTreeMap::new());
    }
    let list = String::from_utf8_lossy(&list).to_ascii_lowercase();
    let stems: Vec<&str> = list
        .lines()
        .map(|line| line.split([',', ';', ' ']).next().unwrap_or_default())
        .collect();
    let mut count: BTreeMap<String, BTreeMap<FormKey, usize>> = BTreeMap::new();
    let mut add = |entry: &serde_json::Value, times: usize| -> Option<()> {
        let pid = entry.get("pid")?.as_u64()?;
        let base = entry.get("base")?.as_str()?.parse::<FormKey>().ok()?;
        let path = format!("proto/critters/{:08}.pro", pid & 0xff_ffff);
        let proto = std::fs::read(layer.join(path)).ok()?;
        let fid = u32::from_be_bytes(proto.get(8..12)?.try_into().ok()?);
        let stem = stems.get((fid & 0xfff) as usize)?;
        if stem.starts_with(map_builder::critters::STEM_PREFIX) {
            let bases = count.entry((*stem).to_owned()).or_default();
            *bases.entry(base).or_insert(0) += times;
        }
        Some(())
    };
    // Those a map holds, and those a script makes.
    for (file, part) in [("map-placements.json", "placed"), ("map-sim.json", "made")] {
        let path = out.join(file);
        let Ok(text) = std::fs::read(&path) else {
            continue;
        };
        let read: serde_json::Value =
            serde_json::from_slice(&text).map_err(|e| fail(format!("{}: {e}", path.display())))?;
        for entry in read
            .get(part)
            .and_then(|p| p.as_array())
            .into_iter()
            .flatten()
        {
            if part == "made"
                || entry.get("critter").and_then(serde_json::Value::as_bool) == Some(true)
            {
                add(entry, 1);
            }
        }
    }
    let most = |bases: BTreeMap<FormKey, usize>| {
        let mut bases: Vec<_> = bases.into_iter().collect();
        bases.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
        bases.into_iter().next().map(|(base, _)| base)
    };
    Ok(count
        .into_iter()
        .filter_map(|(stem, bases)| Some((stem, most(bases)?)))
        .collect())
}

/// The sound files a creature's record names, by kind, through its template
/// and the creature it inherits its sounds from (`CSCR`). `None`: it is a
/// person.
pub(crate) fn creature(
    source: &Source<'_>,
    base: &FormKey,
) -> Result<Option<BTreeMap<u32, String>>, ConvertError> {
    let mut sounds = BTreeMap::new();
    let Some((_, mut raw, record)) = source.actor_supplier(base, MODEL)? else {
        return Ok(Some(sounds));
    };
    if !matches!(record, fnv_esm::Record::Creature(_)) {
        return Ok(None);
    }
    let mut seen = BTreeSet::new();
    loop {
        let mut kind = None;
        for (sig, data) in raw.in_order() {
            match sig {
                "CSDT" => kind = u32_at(data, 0),
                "CSDI" => {
                    if let (Some(kind), Some(file)) = (kind, source.sound_file(&raw.plugin, data)?)
                    {
                        sounds.entry(kind).or_insert(file);
                    }
                }
                _ => {}
            }
        }
        let next = raw.first("CSCR").and_then(|d| u32_at(d, 0));
        let Some(id) = next.filter(|id| *id != 0 && sounds.is_empty()) else {
            return Ok(Some(sounds));
        };
        let key = source.resolve(&raw.plugin, id);
        match source.raw(&key)?.filter(|_| seen.insert(key)) {
            Some(next) => raw = next,
            None => return Ok(Some(sounds)),
        }
    }
}

/// The files of a voice for a topic: what anybody with this voice cries,
/// then what single quests give it. What is said to a friend who hits, or of
/// the player, is no cry. `voices` holds the paths in order.
pub(crate) fn voice_files(voices: &BTreeSet<String>, voice: &str, topic: &str) -> Vec<String> {
    let folder = format!("/{voice}/");
    let middle = format!("_{topic}_");
    let mut found: Vec<(u8, &String)> = voices
        .iter()
        .filter(|path| path.contains(&folder) && path.ends_with(".ogg"))
        .filter_map(|path| {
            let (quest, _) = path.rsplit('/').next()?.split_once(&middle)?;
            // The names cut a long quest off.
            let words = ["genericfri", "genericplayer", "friendlyfire"];
            let rank = match quest {
                "generic" => 0,
                _ if words.iter().any(|word| quest.contains(word)) => return None,
                _ if quest.starts_with("generic") => 1,
                _ => 2,
            };
            Some((rank, path))
        })
        .collect();
    found.sort();
    // One rank only, so that a voice does not mix its cries with a quest's.
    let best = found.first().map(|(rank, _)| *rank);
    found
        .into_iter()
        .filter(|(rank, _)| Some(*rank) == best)
        .map(|(_, path)| path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_cries_what_anybody_with_it_does() {
        let voices: BTreeSet<String> = [
            "sound/voice/a.esm/maleold/generic_hit_00000002_1.ogg",
            "sound/voice/a.esm/maleold/generic_hit_00000002_1.lip",
            "sound/voice/a.esm/maleold/genericadult_hit_00000001_1.ogg",
            "sound/voice/a.esm/maleold/genericadult_deathresponse_00000003_1.ogg",
            "sound/voice/a.esm/maleold/genericfri_hit_00000001_1.ogg",
            "sound/voice/a.esm/maleold/quest_hit_00000001_1.ogg",
            "sound/voice/a.esm/maleold/generic_hit_00000004_1.ogg",
            "sound/voice/a.esm/femalejane/quest_hit_00000001_1.ogg",
            "sound/voice/a.esm/femalejane/genericfri_hit_00000001_1.ogg",
            "sound/voice/a.esm/femaleold/generic_hit_00000002_1.ogg",
        ]
        .map(str::to_owned)
        .into();
        let hit = voice_files(&voices, "maleold", "hit");
        let names: Vec<&str> = hit.iter().filter_map(|p| p.rsplit('/').next()).collect();
        assert_eq!(
            names,
            ["generic_hit_00000002_1.ogg", "generic_hit_00000004_1.ogg"]
        );
        let own = voice_files(&voices, "femalejane", "hit");
        assert_eq!(
            own,
            ["sound/voice/a.esm/femalejane/quest_hit_00000001_1.ogg"]
        );
        // What others say of a death is no cry.
        assert!(voice_files(&voices, "maleold", "death").is_empty());
    }
}
