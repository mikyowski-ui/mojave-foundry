//! The story index (`<out>/story-index.json`, contracts 13.4): every name a
//! scenario may use, resolved from the build's own files, so that the
//! runner never guesses a number:
//!
//! - the maps (stem, number, file) and the start map (the manifest's first
//!   `[[maps]]` row);
//! - every campaign global of the layer's `data/vault13.gam` (name, index,
//!   initial value), and per quest its state globals
//!   (`MF_QUEST_<QUEST>_STAGE`, `_FLAGS`, `_DONE<i>`, `_PEND<i>`) with its
//!   stage list, decoded from the quest record in the MIR as the transpiler
//!   reads it (the done bit of a stage is its position in that sorted list,
//!   31 to a global);
//! - every placed reference of `map-placements.json` (map, elevation, hex,
//!   object id, kind), and per map and elevation the walkable hexes of
//!   `map-sim.json`;
//! - the item PIDs of `map-sim.json`;
//! - every exit grid of the written maps (where it stands, where it
//!   leads), read back with the engine's own map parser;
//! - the town map entrances of the layer's `data/city.txt`, and every
//!   world map area there (number, name, starting state, entrances), with
//!   the marker names a whole-world build's `world-areas.json` gives them;
//! - every reader of the layer (`data/readers/*.toml`) with its entries'
//!   labels and whether an entry is conditional.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use vault_formats::fallout2::city::AreaSize;
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::pro::BasicFlags;
use vault_formats::{
    ByteSource, Dat2Archive, Dat2Provider, GameProfile, HexGrid, LayeredVfs, LocalPrototypeCatalog,
    MemoryDir, ModLayer,
};

/// `story-index.json`'s schema.
pub const SCHEMA: u32 = 1;
/// The file the runner writes under its output directory.
pub const FILE_NAME: &str = "story-index.json";
/// Bits of a quest's done or pending global (transpile's quest rule).
pub const STAGE_BITS: usize = 31;
/// The whole-world partitioner's area table, read when the build has one.
pub const WORLD_AREAS: &str = "world-areas.json";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IndexMap {
    pub stem: String,
    pub number: u32,
    pub file: String,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct IndexGlobal {
    pub index: u32,
    pub initial: i32,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct IndexQuest {
    /// `MF_QUEST_<Q>_STAGE`: the highest stage set.
    pub stage: Option<u32>,
    pub flags: Option<u32>,
    pub done: Vec<u32>,
    pub pend: Vec<u32>,
    /// The quest record's stage numbers, ascending (empty without a MIR).
    pub stages: Vec<i32>,
}

impl IndexQuest {
    /// The done global and bit of `stage`.
    pub fn done_bit(&self, stage: i32) -> Option<(u32, u32)> {
        let position = self.stages.iter().position(|s| *s == stage)?;
        let global = *self.done.get(position / STAGE_BITS)?;
        Some((global, (position % STAGE_BITS) as u32))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IndexRef {
    pub reference: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_editor_id: Option<String>,
    pub map: String,
    pub elevation: u8,
    pub hex: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub kind: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_of: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexExit {
    pub map: String,
    pub elevation: u8,
    pub hex: i32,
    /// The destination map number (-1: the town map; 0 or -2: the world
    /// map, as the engine reads exit grids).
    pub to_map: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_stem: Option<String>,
    pub to_hex: i32,
    pub to_elevation: i32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexEntrance {
    /// The entrance's slot in its area (what the town map's marker index
    /// is).
    pub index: usize,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    pub elevation: i32,
    pub hex: i32,
}

/// One entrance of a world map area (`entrance_<slot>` of `city.txt`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexAreaEntrance {
    pub index: usize,
    /// `On` at the start.
    pub on: bool,
    /// The map's lookup name.
    pub label: String,
    /// The map's stem, when `maps.txt` names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    pub elevation: i32,
    pub hex: i32,
    /// It has a town map marker (its picture position is not -1, -1).
    pub marker: bool,
    /// Off at the start, and shown once the player was where he finds it
    /// (`found_on` of `world-areas.json`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub found: bool,
}

/// One world map area of the layer's `data/city.txt`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexArea {
    pub number: u32,
    /// `area_name`.
    pub name: String,
    /// `start_state=On`: known on the world map from the start.
    pub start_known: bool,
    /// The radius of its circle on the world map, in pixels (`size`).
    pub radius: i32,
    pub entrances: Vec<IndexAreaEntrance>,
    /// From `world-areas.json`: the map marker's form key and editor id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
}

impl IndexArea {
    /// The entrance a travel takes: `slot`, or the first entrance on at
    /// the start (the engine's straight entry takes its first known one).
    pub fn entrance(&self, slot: Option<u32>) -> Option<&IndexAreaEntrance> {
        match slot {
            Some(slot) => self.entrances.iter().find(|e| e.index == slot as usize),
            None => self
                .entrances
                .iter()
                .find(|e| e.on)
                .or(self.entrances.first()),
        }
    }
    /// The town map marker an entrance's slot has: its position among the
    /// entrances on at the start that have a marker (the town map shows
    /// the known ones), or why it has none. One that is found on the way is
    /// taken to be shown, and behind those that always are: the travel fails
    /// when it is not.
    pub fn marker_of(&self, slot: usize) -> Result<usize, String> {
        let entrance = self
            .entrances
            .iter()
            .find(|e| e.index == slot)
            .ok_or_else(|| format!("area {} has no entrance {slot}", self.number))?;
        if !entrance.marker {
            return Err(format!(
                "entrance {slot} of area {} has no town map marker (-1, -1)",
                self.number
            ));
        }
        if !entrance.on && !entrance.found {
            return Err(format!(
                "entrance {slot} of area {} is Off at the start: the town map shows no marker \
                 for it",
                self.number
            ));
        }
        Ok(self
            .entrances
            .iter()
            .filter(|e| e.index < slot && e.on && e.marker)
            .count())
    }
    /// The maps of the area's entrances, by stem.
    pub fn maps(&self) -> BTreeSet<&str> {
        self.entrances
            .iter()
            .filter_map(|e| e.map.as_deref())
            .collect()
    }
}

/// `world-areas.json` (schema 1), as far as the index reads it.
#[derive(Debug, Clone, Deserialize)]
struct WorldAreas {
    schema_version: u32,
    #[serde(default)]
    areas: Vec<WorldArea>,
}

#[derive(Debug, Clone, Deserialize)]
struct WorldArea {
    area: u32,
    #[serde(default)]
    marker: Option<String>,
    #[serde(default)]
    editor_id: Option<String>,
    #[serde(default)]
    entrances: Vec<WorldEntrance>,
}

#[derive(Debug, Clone, Deserialize)]
struct WorldEntrance {
    index: usize,
    #[serde(default)]
    found_on: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexReaderEntry {
    /// One-based position in the reader's file.
    pub position: usize,
    pub id: String,
    pub label: String,
    /// Shown only while a global holds a value (`condition_gvar`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub conditional: bool,
    /// That global and the least value that shows the entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<(u32, i32)>,
}

/// A terminal's skill lock.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct IndexLock {
    pub skill: u32,
    /// The global that is 1 once the lock is passed.
    pub unlocked: u32,
    /// Failed attempts before the lockout.
    pub attempts: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexReader {
    pub id: String,
    pub kind: String,
    /// Its skill lock, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<IndexLock>,
    pub entries: Vec<IndexReaderEntry>,
}

/// See the module notes.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct StoryIndex {
    pub schema: u32,
    pub game: String,
    pub logic_only: bool,
    pub layer: String,
    pub start_map: String,
    pub maps: Vec<IndexMap>,
    pub globals: BTreeMap<String, IndexGlobal>,
    pub quests: BTreeMap<String, IndexQuest>,
    pub references: Vec<IndexRef>,
    pub items: BTreeMap<String, u32>,
    pub exits: Vec<IndexExit>,
    pub town_entrances: Vec<IndexEntrance>,
    /// Every world map area of `data/city.txt`, by number.
    pub areas: Vec<IndexArea>,
    pub readers: Vec<IndexReader>,
    /// Per map stem and elevation, the walkable hexes (not written).
    #[serde(skip)]
    pub walkable: BTreeMap<(String, u8), BTreeSet<i32>>,
    /// Per map stem and elevation, the hexes a blocking object of the
    /// written map stands on (not flat, not marked non-blocking, not an
    /// exit grid; not written): a teleport beside an object avoids them.
    #[serde(skip)]
    pub occupied: BTreeMap<(String, u8), BTreeSet<i32>>,
    /// Per map, its object ids as the engine numbers them when the map is
    /// the first one loaded after the new game (map id to engine id; only
    /// those that differ): [`engine_ids`].
    pub first_load_ids: BTreeMap<String, BTreeMap<u32, u32>>,
    /// Per map stem and written object id, the script list index of the
    /// program on the object (not written): a terminal's reader is named
    /// after it.
    #[serde(skip)]
    pub programs: BTreeMap<(String, u32), i32>,
    /// The PIDs of the layer's weapons without a second attack mode (not
    /// written): the engine refuses such an attack as out of range.
    #[serde(skip)]
    pub one_mode: BTreeSet<u32>,
    /// Notes on what could not be read (written).
    pub notes: Vec<String>,
}

/// The PID of a weapon prototype whose second attack mode is none (SPEC-003
/// 2.6: item subtype 3, the second nibble of the extended flags).
fn one_mode(pro: &[u8]) -> Option<u32> {
    let word = |at: usize| Some(u32::from_be_bytes(pro.get(at..at + 4)?.try_into().ok()?));
    (word(32)? == 3 && word(24)? & 0xf0 == 0)
        .then(|| word(0))
        .flatten()
}

/// Parses `vault13.gam`'s global lines (`NAME := value;` or
/// `NAME = value;`) in order: name, initial value.
pub fn parse_gam(text: &str) -> Vec<(String, i32)> {
    let mut out = Vec::new();
    let mut in_globals = false;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        if line.starts_with("GAME_GLOBAL_VARS") {
            in_globals = true;
            continue;
        }
        if line.ends_with(':') && !line.contains('=') {
            in_globals = line.starts_with("GAME_GLOBAL_VARS");
            continue;
        }
        if !in_globals {
            continue;
        }
        let Some((name, rest)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim_end_matches(':').trim();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let value = rest.trim().trim_end_matches(';').trim();
        if let Ok(v) = value.parse::<i32>() {
            out.push((name.to_owned(), v));
        }
    }
    out
}

/// The quest state globals by quest (upper-case editor id).
pub fn quests_of(globals: &BTreeMap<String, IndexGlobal>) -> BTreeMap<String, IndexQuest> {
    let mut quests: BTreeMap<String, IndexQuest> = BTreeMap::new();
    for (name, g) in globals {
        let Some(rest) = name.strip_prefix("MF_QUEST_") else {
            continue;
        };
        let Some((quest, field)) = rest.rsplit_once('_') else {
            continue;
        };
        let q = quests.entry(quest.to_owned()).or_default();
        if field == "STAGE" {
            q.stage = Some(g.index);
        } else if field == "FLAGS" {
            q.flags = Some(g.index);
        } else if let Some(n) = field
            .strip_prefix("DONE")
            .and_then(|n| n.parse::<usize>().ok())
        {
            if q.done.len() <= n {
                q.done.resize(n + 1, u32::MAX);
            }
            q.done[n] = g.index;
        } else if let Some(n) = field
            .strip_prefix("PEND")
            .and_then(|n| n.parse::<usize>().ok())
        {
            if q.pend.len() <= n {
                q.pend.resize(n + 1, u32::MAX);
            }
            q.pend[n] = g.index;
        }
    }
    quests.retain(|_, q| q.stage.is_some());
    quests
}

/// The hub area's entrances of a `city.txt` (its last `[Area` section, as
/// the layer writes the town there): slot, lookup name, elevation, hex.
pub fn parse_city_entrances(text: &str) -> Vec<(usize, String, i32, i32)> {
    let Some(at) = text.rfind("[Area") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text[at..].lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("entrance_") else {
            continue;
        };
        let Some((slot, value)) = rest.split_once('=') else {
            continue;
        };
        let Ok(slot) = slot.trim().parse::<usize>() else {
            continue;
        };
        let fields: Vec<&str> = value.split(',').map(str::trim).collect();
        if fields.len() >= 6 && fields[0].eq_ignore_ascii_case("on") {
            let elevation = fields[4].parse().unwrap_or(0);
            let hex = fields[5].parse().unwrap_or(-1);
            out.push((slot, fields[3].to_owned(), elevation, hex));
        }
    }
    out
}

/// One `[Area NN]` section of a `city.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityArea {
    pub number: u32,
    pub name: String,
    pub start_on: bool,
    /// `size`: the radius of its circle on the world map, in pixels.
    pub radius: i32,
    /// slot, on, lookup name, elevation, hex, town map marker.
    pub entrances: Vec<(usize, bool, String, i32, i32, bool)>,
}

/// Every area of a `city.txt`, in file order: its number (the section's),
/// `area_name`, `start_state` and `entrance_<slot>` lines.
pub fn parse_city_areas(text: &str) -> Vec<CityArea> {
    let mut out: Vec<CityArea> = Vec::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if let Some(rest) = line.strip_prefix("[Area") {
            let number = rest.trim().trim_end_matches(']').trim().parse::<u32>();
            if let Ok(number) = number {
                out.push(CityArea {
                    number,
                    name: String::new(),
                    start_on: false,
                    radius: AreaSize::default().radius(),
                    entrances: Vec::new(),
                });
            }
            continue;
        }
        if line.starts_with('[') {
            continue;
        }
        let Some(area) = out.last_mut() else { continue };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key == "area_name" {
            area.name = value.to_owned();
        } else if key == "start_state" {
            area.start_on = value.eq_ignore_ascii_case("on");
        } else if key == "size" {
            let sizes = [AreaSize::Small, AreaSize::Medium, AreaSize::Large];
            if let Some(size) = sizes
                .into_iter()
                .find(|s| value.eq_ignore_ascii_case(&format!("{s:?}")))
            {
                area.radius = size.radius();
            }
        } else if let Some(slot) = key
            .strip_prefix("entrance_")
            .and_then(|s| s.parse::<usize>().ok())
        {
            let fields: Vec<&str> = value.split(',').map(str::trim).collect();
            if fields.len() >= 6 {
                area.entrances.push((
                    slot,
                    fields[0].eq_ignore_ascii_case("on"),
                    fields[3].to_owned(),
                    fields[4].parse().unwrap_or(-1),
                    fields[5].parse().unwrap_or(-1),
                    !(fields[1] == "-1" && fields[2] == "-1"),
                ));
            }
        }
    }
    out
}

/// `lookup_name` to map stem from a `maps.txt`.
pub fn parse_lookup_names(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut name: Option<String> = None;
    let mut file: Option<String> = None;
    let mut flush = |name: &mut Option<String>, file: &mut Option<String>| {
        if let (Some(n), Some(f)) = (name.take(), file.take()) {
            out.insert(n, f);
        }
    };
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if line.starts_with("[Map") {
            flush(&mut name, &mut file);
        } else if let Some((k, v)) = line.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "lookup_name" => name = Some(v.trim().to_owned()),
                "map_name" => {
                    file = Some(
                        v.trim()
                            .to_ascii_lowercase()
                            .trim_end_matches(".map")
                            .to_owned(),
                    );
                }
                _ => {}
            }
        }
    }
    flush(&mut name, &mut file);
    out
}

/// A message file's lines: number to text.
pub fn parse_msg(text: &str) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix('{') else {
            continue;
        };
        let Some((number, rest)) = rest.split_once('}') else {
            continue;
        };
        let Ok(number) = number.trim().parse::<u32>() else {
            continue;
        };
        // {n}{sound}{text}
        let Some(rest) = rest.strip_prefix('{') else {
            continue;
        };
        let Some((_, rest)) = rest.split_once('}') else {
            continue;
        };
        let text = rest
            .strip_prefix('{')
            .unwrap_or(rest)
            .trim_end()
            .trim_end_matches('}');
        out.insert(number, text.to_owned());
    }
    out
}

/// The attempts of a reader file that names none (SPEC-024a 2.6.3).
const DEFAULT_ATTEMPTS: u32 = 3;

/// One reader's file and messages.
pub fn parse_reader(
    id: &str,
    toml_text: &str,
    msg_text: Option<&str>,
) -> Result<IndexReader, String> {
    let table: toml::Table = toml::from_str(toml_text).map_err(|e| format!("reader {id}: {e}"))?;
    let kind = table
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let messages = msg_text.map(parse_msg).unwrap_or_default();
    let mut entries = Vec::new();
    if let Some(list) = table.get("entry").and_then(|v| v.as_array()) {
        if list.len() > 4096 {
            return Err(format!("reader {id}: {} entries", list.len()));
        }
        for (k, e) in list.iter().enumerate() {
            let id = e
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let text = e
                .get("text")
                .and_then(toml::Value::as_integer)
                .and_then(|n| u32::try_from(n).ok());
            let label = text
                .and_then(|n| messages.get(&n).cloned())
                .unwrap_or_default();
            entries.push(IndexReaderEntry {
                position: k + 1,
                id,
                label,
                conditional: e.get("condition_gvar").is_some(),
                condition: e
                    .get("condition_gvar")
                    .and_then(toml::Value::as_integer)
                    .and_then(|g| u32::try_from(g).ok())
                    .map(|g| {
                        let min = e.get("condition_min").and_then(toml::Value::as_integer);
                        (g, min.and_then(|m| i32::try_from(m).ok()).unwrap_or(0))
                    }),
            });
        }
    }
    let number = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|n| u32::try_from(n).ok())
    };
    let lock = match (number("lock_skill"), number("unlocked_gvar")) {
        (Some(skill), Some(unlocked)) => Some(IndexLock {
            skill,
            unlocked,
            attempts: number("attempts").unwrap_or(DEFAULT_ATTEMPTS),
        }),
        _ => None,
    };
    Ok(IndexReader {
        id: id.to_owned(),
        kind,
        lock,
        entries,
    })
}

impl StoryIndex {
    /// Builds the index of the build in `build` (its `mods/mojave`,
    /// `map-placements.json`, `map-sim.json`, `mir/`), reading map
    /// prototypes from the Fallout 2 install `f2`.
    pub fn build(build: &Path, f2: &Path) -> Result<Self, String> {
        let layer = build.join("mods").join("mojave");
        let read_text = |path: PathBuf| {
            std::fs::read(&path)
                .map(|b| b.iter().map(|&c| char::from(c)).collect::<String>())
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        let index = crate::placements::read(build)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!(
                    "{}: no map-placements.json (not a map stage output)",
                    build.display()
                )
            })?;
        let facts = crate::placements::read_facts(build)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{}: no map-sim.json", build.display()))?;
        let manifest = read_text(layer.join("vault-mod.toml"))?;
        let mut out = StoryIndex {
            schema: SCHEMA,
            game: index.game.clone(),
            logic_only: crate::logic_only::is_logic_only(build),
            layer: index.layer.clone(),
            ..StoryIndex::default()
        };
        let items = layer.join("proto").join("items");
        if items.is_dir() {
            for entry in std::fs::read_dir(&items).map_err(|e| e.to_string())? {
                let path = entry.map_err(|e| e.to_string())?.path();
                if path.extension().is_some_and(|e| e == "pro") {
                    let pro =
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    out.one_mode.extend(one_mode(&pro));
                }
            }
        }
        out.maps = index
            .maps
            .iter()
            .map(|m| IndexMap {
                stem: m.stem.clone(),
                number: m.number,
                file: m.file.clone(),
            })
            .collect();
        // The start map: the manifest's first `[[maps]]` file.
        let mut in_maps = false;
        for line in manifest.lines() {
            let line = line.trim();
            if line.starts_with("[[") || line.starts_with('[') {
                in_maps = line == "[[maps]]";
                continue;
            }
            if in_maps
                && let Some(v) = line.strip_prefix("file")
                && let Some(v) = v.trim_start().strip_prefix('=')
            {
                let file = v.trim().trim_matches('"');
                out.start_map = file
                    .trim_start_matches("maps/")
                    .trim_end_matches(".map")
                    .to_owned();
                break;
            }
        }
        if out.start_map.is_empty() {
            out.start_map = out.maps.first().map(|m| m.stem.clone()).unwrap_or_default();
        }
        // Globals and quests.
        match read_text(layer.join("data").join("vault13.gam")) {
            Ok(text) => {
                for (k, (name, initial)) in parse_gam(&text).into_iter().enumerate() {
                    out.globals.entry(name).or_insert(IndexGlobal {
                        index: k as u32,
                        initial,
                    });
                }
            }
            Err(e) => out.notes.push(format!(
                "no globals: {e} (the simulation stage has not run)"
            )),
        }
        out.quests = quests_of(&out.globals);
        let wanted: BTreeSet<String> = out.quests.keys().cloned().collect();
        match quest_stages(&build.join("mir"), &wanted) {
            Ok(stages) => {
                for (quest, q) in &mut out.quests {
                    if let Some(list) = stages.get(quest) {
                        q.stages = list.clone();
                    }
                }
            }
            Err(e) => out.notes.push(format!("no quest stages: {e}")),
        }
        // References and walkable hexes.
        for p in &index.placed {
            let Some(reference) = &p.reference else {
                continue;
            };
            out.references.push(IndexRef {
                reference: reference.clone(),
                editor_id: p.editor_id.clone(),
                base_editor_id: p.base_editor_id.clone(),
                map: p.map.clone(),
                elevation: p.elevation,
                hex: p.hex,
                object_id: p.object_id,
                pid: p.pid,
                kind: format!("{:?}", p.kind).to_ascii_lowercase(),
                hidden: p.hidden,
                presence_of: p.presence_of.clone(),
            });
        }
        for m in &facts.maps {
            for w in &m.walkable {
                let hexes = w.hexes().map_err(|e| e.to_string())?;
                out.walkable.insert(
                    (m.stem.clone(), w.elevation),
                    hexes.into_iter().map(|h| h as i32).collect(),
                );
            }
        }
        out.items = facts.items.clone();
        // Town map entrances and the world map's areas.
        if let Ok(city) = read_text(layer.join("data").join("city.txt")) {
            let names = read_text(layer.join("data").join("maps.txt"))
                .map(|t| parse_lookup_names(&t))
                .unwrap_or_default();
            out.areas = parse_city_areas(&city)
                .into_iter()
                .map(|a| IndexArea {
                    number: a.number,
                    name: a.name,
                    start_known: a.start_on,
                    radius: a.radius,
                    entrances: a
                        .entrances
                        .into_iter()
                        .map(
                            |(index, on, label, elevation, hex, marker)| IndexAreaEntrance {
                                map: names.get(&label).cloned(),
                                index,
                                on,
                                label,
                                elevation,
                                hex,
                                marker,
                                found: false,
                            },
                        )
                        .collect(),
                    marker: None,
                    editor_id: None,
                })
                .collect();
            out.areas.sort_by_key(|a| a.number);
            out.areas.dedup_by_key(|a| a.number);
            if let Err(e) = out.read_world_areas(&build.join(WORLD_AREAS)) {
                out.notes.push(e);
            }
            out.town_entrances = parse_city_entrances(&city)
                .into_iter()
                .map(|(index, label, elevation, hex)| IndexEntrance {
                    map: names.get(&label).cloned(),
                    index,
                    label,
                    elevation,
                    hex,
                })
                .collect();
        }
        // Readers.
        let readers = layer.join("data").join("readers");
        if let Ok(dir) = std::fs::read_dir(&readers) {
            let mut files: Vec<PathBuf> = dir
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            files.sort();
            for path in files {
                let id = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let text = read_text(path.clone())?;
                let msg = read_text(
                    layer
                        .join("text")
                        .join("english")
                        .join("game")
                        .join(format!("rdr_{id}.msg")),
                )
                .ok();
                out.readers.push(parse_reader(&id, &text, msg.as_deref())?);
            }
        }
        // Exit grids, read back from the written maps.
        match read_maps(&layer, f2, &out.maps) {
            Ok(read) => {
                out.exits = read.exits;
                out.first_load_ids = read.ids;
                out.occupied = read.occupied;
                out.programs = read.programs;
            }
            Err(e) => out
                .notes
                .push(format!("the written maps were not read back: {e}")),
        }
        if !out.logic_only {
            out.notes.push(
                "object ids: the engine renumbers a loaded map's object whose id an object of \
                 the world already holds (the player is 1); the first map's ids are predicted \
                 for its load right after the new game, other maps' as written but id 1"
                    .to_owned(),
            );
        }
        Ok(out)
    }

    /// Names the areas of `city.txt` after `world-areas.json`'s markers,
    /// when the build has one.
    fn read_world_areas(&mut self, path: &Path) -> Result<(), String> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Ok(());
        };
        let table: WorldAreas =
            serde_json::from_str(&text).map_err(|e| format!("{WORLD_AREAS}: {e}"))?;
        if table.schema_version != 1 {
            return Err(format!(
                "{WORLD_AREAS}: schema {}, this runner reads 1",
                table.schema_version
            ));
        }
        let mut missing = Vec::new();
        for w in table.areas {
            match self.areas.iter_mut().find(|a| a.number == w.area) {
                Some(a) => {
                    a.marker = w.marker.filter(|m| !m.is_empty());
                    a.editor_id = w.editor_id.filter(|e| !e.is_empty());
                    let found: BTreeSet<usize> = w
                        .entrances
                        .iter()
                        .filter(|e| e.found_on.is_some())
                        .map(|e| e.index)
                        .collect();
                    for e in &mut a.entrances {
                        e.found = found.contains(&e.index);
                    }
                }
                None => missing.push(w.area.to_string()),
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "{WORLD_AREAS}: areas {} are not in data/city.txt (the engine does not know them)",
                missing.join(", ")
            ));
        }
        Ok(())
    }

    /// A world map area by number or name: `city.txt`'s `area_name`, or a
    /// marker's editor id (with or without `editor:`) or form key.
    pub fn area(&self, area: &super::scenario::AreaRef) -> Result<&IndexArea, String> {
        let known = || {
            let numbers: Vec<String> = self.areas.iter().map(|a| a.number.to_string()).collect();
            if numbers.is_empty() {
                "the layer has no data/city.txt".to_owned()
            } else {
                format!("the layer's data/city.txt has areas {}", numbers.join(", "))
            }
        };
        match area {
            super::scenario::AreaRef::Number(n) => self
                .areas
                .iter()
                .find(|a| a.number == *n)
                .ok_or_else(|| format!("area {n} is not on the world map ({})", known())),
            super::scenario::AreaRef::Name(name) => {
                let bare = name.strip_prefix("editor:").unwrap_or(name);
                let hits: Vec<&IndexArea> = self
                    .areas
                    .iter()
                    .filter(|a| {
                        a.name.eq_ignore_ascii_case(name)
                            || a.editor_id
                                .as_deref()
                                .is_some_and(|e| e.eq_ignore_ascii_case(bare))
                            || a.marker
                                .as_deref()
                                .is_some_and(|m| m.eq_ignore_ascii_case(name))
                    })
                    .collect();
                match hits.as_slice() {
                    [one] => Ok(one),
                    [] => Err(format!(
                        "no world map area is named \"{name}\" (an area_name of data/city.txt{}; {})",
                        if self.areas.iter().any(|a| a.marker.is_some()) {
                            ", or a marker's editor id or form key in world-areas.json"
                        } else {
                            ""
                        },
                        known()
                    )),
                    many => Err(format!(
                        "\"{name}\" names areas {}; give the number",
                        many.iter()
                            .map(|a| a.number.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                }
            }
        }
    }

    /// Every placed entry `r` names (an original and its presence copies),
    /// in the index's order.
    pub fn references_of(&self, r: &str) -> Vec<&IndexRef> {
        self.references
            .iter()
            .filter(|x| ref_matches(x, r))
            .collect()
    }

    /// The placed entry the engine's object `id` is, on the map the game
    /// started on, in words (`None`: no placed entry has that id).
    pub fn name_of_object(&self, id: u32) -> Option<&str> {
        self.references
            .iter()
            .find(|r| {
                r.object_id.is_some_and(|written| {
                    self.engine_id(&r.map, written, &self.start_map)
                        .is_ok_and(|engine| engine == id)
                })
            })
            .map(|r| r.reference.as_str())
    }

    pub fn map_number(&self, stem: &str) -> Option<u32> {
        self.maps
            .iter()
            .find(|m| m.stem.eq_ignore_ascii_case(stem))
            .map(|m| m.number)
    }

    pub fn map_stem(&self, number: i32) -> Option<&str> {
        self.maps
            .iter()
            .find(|m| i64::from(m.number) == i64::from(number))
            .map(|m| m.stem.as_str())
    }

    /// A global by name (case-insensitive) or index.
    pub fn global(&self, global: &super::scenario::GlobalRef) -> Result<(String, u32), String> {
        match global {
            super::scenario::GlobalRef::Index(i) => Ok((format!("GVAR {i}"), *i)),
            super::scenario::GlobalRef::Name(name) => self
                .globals
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(n, g)| (n.clone(), g.index))
                .ok_or_else(|| {
                    format!("no global `{name}` in the layer's vault13.gam (story-index.json lists them)")
                }),
        }
    }

    /// A quest by editor id (case-insensitive).
    pub fn quest(&self, quest: &str) -> Result<&IndexQuest, String> {
        self.quests.get(&quest.to_ascii_uppercase()).ok_or_else(|| {
            format!(
                "no state globals for quest `{quest}` (MF_QUEST_{}_STAGE is not in the layer's \
                 vault13.gam: the quest is not in the build)",
                quest.to_ascii_uppercase()
            )
        })
    }

    /// The placed reference `r` names, preferring one on `map` and one not
    /// hidden: a form key (also matching a presence copy of it),
    /// `editor:<id>` or `base:<id>`.
    pub fn reference(&self, r: &str, map: Option<&str>) -> Result<&IndexRef, String> {
        let mut found = self.references_of(r);
        if found.is_empty() {
            return Err(format!(
                "`{r}` is not placed in this build (map-placements.json)"
            ));
        }
        found.sort_by_key(|x| {
            (
                map.is_some_and(|m| !x.map.eq_ignore_ascii_case(m)),
                x.hidden,
                x.presence_of.is_some(),
            )
        });
        Ok(found[0])
    }

    /// An item's PID: a form key in `map-sim.json`'s items, or a placed
    /// item's base (`editor:` / `base:`).
    pub fn item_pid(&self, item: &str) -> Result<u32, String> {
        if let Some(pid) = self
            .items
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(item))
            .map(|(_, p)| *p)
        {
            return Ok(pid);
        }
        Err(format!(
            "`{item}` has no item prototype in this build (map-sim.json's items list the forms \
             the layer gives prototypes)"
        ))
    }

    /// Where a teleport puts the player to act on the object at `hex`: a
    /// walkable neighbour no exit grid and no placed object stands on; else
    /// [`near_hex`] (a free walkable hex within four steps); else a walkable
    /// neighbour an object stands on; else a neighbour no placed object and
    /// no exit grid stands on (an object in a closed or blocked spot is
    /// reached from beside it, as a click from there would). Never an exit
    /// grid: the engine takes the player off the map the moment it stands on
    /// one (a door's own grids lie beside it).
    ///
    /// [`near_hex`]: StoryIndex::near_hex
    pub fn beside_hex(&self, map: &str, elevation: u8, hex: i32) -> Option<i32> {
        let open = self.walkable.get(&(map.to_owned(), elevation));
        let grids = self.exit_hexes(map, elevation);
        let neighbours: Vec<i32> = (0..6u8)
            .filter_map(|o| HexGrid::neighbor(hex, o).ok().flatten())
            .collect();
        let placed: BTreeSet<i32> = self
            .references
            .iter()
            .filter(|r| r.map.eq_ignore_ascii_case(map) && r.elevation == elevation)
            .map(|r| r.hex)
            .chain(
                self.occupied
                    .get(&(map.to_owned(), elevation))
                    .into_iter()
                    .flatten()
                    .copied(),
            )
            .collect();
        let walkable = |h: &i32| open.is_some_and(|o| o.contains(h)) && !grids.contains(h);
        // A walkable neighbour no object stands on first (an object there
        // may block it), then a free walkable hex a few steps away, and only
        // then a walkable neighbour something stands on (the engine refuses
        // a teleport onto a blocking object's hex).
        if let Some(h) = (neighbours.iter().copied())
            .filter(|h| walkable(h) && !placed.contains(h))
            .min()
            .or_else(|| self.near_hex(map, elevation, hex))
            .or_else(|| neighbours.iter().copied().filter(walkable).min())
        {
            return Some(h);
        }
        let taken: BTreeSet<i32> = placed.into_iter().chain(grids).collect();
        neighbours
            .iter()
            .copied()
            .filter(|h| !taken.contains(h))
            .min()
            .or_else(|| self.near_hex(map, elevation, hex))
    }

    /// Who or what the written map puts on a hex, so that a walk ends
    /// beside it.
    pub fn taker(&self, map: &str, elevation: u8, hex: i32) -> Option<String> {
        let placed = self.references.iter().find(|r| {
            r.map.eq_ignore_ascii_case(map) && r.elevation == elevation && r.hex == hex && !r.hidden
        });
        if let Some(r) = placed {
            return Some(format!("`{}`", r.reference));
        }
        self.occupied
            .get(&(map.to_owned(), elevation))
            .is_some_and(|o| o.contains(&hex))
            .then(|| "a blocking object".to_owned())
    }

    /// A walkable hex of `map` on `elevation` near `hex` (1 to 4 steps,
    /// nearest first, then lowest), not `hex` itself, no exit grid and no
    /// hex a blocking object stands on.
    pub fn near_hex(&self, map: &str, elevation: u8, hex: i32) -> Option<i32> {
        let open = self.walkable.get(&(map.to_owned(), elevation))?;
        let grids = self.exit_hexes(map, elevation);
        let occupied = self.occupied.get(&(map.to_owned(), elevation));
        let mut best: Option<(i32, i32)> = None;
        for &h in open {
            if h == hex || grids.contains(&h) || occupied.is_some_and(|o| o.contains(&h)) {
                continue;
            }
            let Ok(d) = HexGrid::lattice_distance(h, hex) else {
                continue;
            };
            if (1..=4).contains(&d) && best.is_none_or(|b| (d, h) < b) {
                best = Some((d, h));
            }
        }
        best.map(|(_, h)| h)
    }

    /// The exit grid hexes of `map` on `elevation`: a player standing on
    /// one leaves the map.
    pub(crate) fn exit_hexes(&self, map: &str, elevation: u8) -> BTreeSet<i32> {
        self.exits
            .iter()
            .filter(|x| x.map.eq_ignore_ascii_case(map) && x.elevation == elevation)
            .map(|x| x.hex)
            .collect()
    }

    /// The id the engine gives the object written with `id` on `map`, in
    /// a game started on `first` ([`engine_ids`]): a logic-only build's ids
    /// are kept (they never meet the engine's own); on the first map, its
    /// load's renumbering; elsewhere the id as written, but id 1 (the
    /// player's), whose object the engine moves to an id of its choosing.
    pub fn engine_id(&self, map: &str, id: u32, first: &str) -> Result<u32, String> {
        if self.logic_only {
            return Ok(id);
        }
        if map.eq_ignore_ascii_case(first) {
            return Ok(self
                .first_load_ids
                .get(map)
                .and_then(|ids| ids.get(&id))
                .copied()
                .unwrap_or(id));
        }
        if id == 1 {
            return Err(format!(
                "object 1 of `{map}` takes an id the engine chooses when the map loads (the \
                 player holds 1): not reachable by id in this build"
            ));
        }
        Ok(id)
    }

    /// The skill lock of a placed terminal: that of the first reader of its
    /// program (`r<script list index>-1`); why it has none.
    pub fn terminal_lock(&self, terminal: &IndexRef) -> Result<IndexLock, String> {
        let name = &terminal.reference;
        let program = terminal
            .object_id
            .and_then(|id| self.programs.get(&(terminal.map.clone(), id)))
            .ok_or_else(|| format!("`{name}` has no program: it is no terminal"))?;
        let id = format!("r{program}-1");
        let reader = self
            .readers
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("`{name}` opens no reader (no {id}): it is no terminal"))?;
        reader
            .lock
            .ok_or_else(|| format!("`{name}` (reader {id}) has no skill lock: open it with `use`"))
    }

    /// The entry of that label, when one reader alone has it and a global
    /// decides whether it is shown.
    pub(super) fn offered(&self, label: &str) -> Option<super::plan::Offered> {
        let (reader, position) = self.reader_entry(label).ok()?;
        let found = self.readers.iter().find(|r| r.id == reader)?;
        let (global, min) = found.entries.get(position as usize - 1)?.condition?;
        Some(super::plan::Offered {
            reader,
            label: label.to_owned(),
            global,
            min,
        })
    }

    /// The reader entry a label names: (reader id, number key) when the
    /// label is on exactly one reader and no conditional entry stands
    /// before it; else why not.
    pub fn reader_entry(&self, label: &str) -> Result<(String, u32), String> {
        let want = label.trim().to_ascii_lowercase();
        let hits: Vec<(&IndexReader, &IndexReaderEntry)> = self
            .readers
            .iter()
            .flat_map(|r| r.entries.iter().map(move |e| (r, e)))
            .filter(|(_, e)| e.label.trim().to_ascii_lowercase() == want)
            .collect();
        let readers: BTreeSet<&str> = hits.iter().map(|(r, _)| r.id.as_str()).collect();
        match hits.as_slice() {
            [] => Err(format!("no reader entry is labelled \"{label}\"")),
            [(reader, entry)] => {
                if reader.entries[..entry.position - 1]
                    .iter()
                    .any(|e| e.conditional)
                {
                    return Err(format!(
                        "\"{label}\" is entry {} of reader {}, but a conditional entry stands \
                         before it: its number key depends on the state; give `entry`",
                        entry.position, reader.id
                    ));
                }
                if entry.position > 9 {
                    return Err(format!(
                        "\"{label}\" is entry {} of reader {}: past the nine number keys",
                        entry.position, reader.id
                    ));
                }
                Ok((reader.id.clone(), entry.position as u32))
            }
            _ => Err(format!(
                "\"{label}\" labels {} entries ({}); give `entry`",
                hits.len(),
                readers.into_iter().collect::<Vec<_>>().join(", ")
            )),
        }
    }
}

/// Whether the placed entry `x` is one `r` names: a form key (also
/// matching a presence copy of it), `editor:<id>` or `base:<id>`.
fn ref_matches(x: &IndexRef, r: &str) -> bool {
    if let Some(id) = r.strip_prefix("editor:") {
        x.editor_id
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(id))
    } else if let Some(id) = r.strip_prefix("base:") {
        x.base_editor_id
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(id))
    } else {
        x.reference.eq_ignore_ascii_case(r)
            || x.presence_of
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(r))
    }
}

/// Each quest's stage numbers, ascending (upper-case editor id): the
/// stages of its record (empty ones too) as the transpiler reads them, from
/// the MIR's raw subrecords. Only the quests in `wanted` are decoded.
fn quest_stages(
    mir_dir: &Path,
    wanted: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<i32>>, String> {
    let mir = mir::Mir::open(mir_dir).map_err(|e| e.to_string())?;
    let records = mir.records().map_err(|e| e.to_string())?;
    let conn = records.connection();
    let mut statement = conn
        .prepare(
            "SELECT editor_id, form FROM quests WHERE editor_id IS NOT NULL ORDER BY editor_id",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut forms = Vec::new();
    for row in rows {
        let (editor_id, form) = row.map_err(|e| e.to_string())?;
        if wanted.contains(&editor_id.to_ascii_uppercase()) {
            forms.push((editor_id.to_ascii_uppercase(), form));
        }
    }
    let mut out: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for (quest, form) in forms {
        let Ok(key) = form.parse::<mir::FormKey>() else {
            continue;
        };
        let subs = records.raw_subrecords(&key).map_err(|e| e.to_string())?;
        if subs.is_empty() || subs.len() > 100_000 {
            continue;
        }
        let mut raw = fnv_esm::RawRecord::new(b"QUST", 0u32);
        for (sig, data) in subs {
            if let [a, b, c, d] = *sig.as_bytes() {
                raw = raw.with(&[a, b, c, d], data);
            }
        }
        if let fnv_esm::Record::Quest(q) = raw.decode() {
            let mut stages: Vec<i32> = q.stages.iter().map(|s| i32::from(s.index)).collect();
            stages.sort_unstable();
            stages.dedup();
            out.insert(quest, stages);
        }
    }
    Ok(out)
}

/// The layer's `maps/` and `proto/` files, for the map parser.
fn layer_files(layer: &Path) -> Result<Vec<(String, ByteSource)>, String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, ByteSource)>) -> Result<(), String> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, root, out)?;
            } else {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase();
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                out.push((rel, ByteSource::new(bytes).map_err(|e| e.to_string())?));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for sub in ["maps", "proto"] {
        let dir = layer.join(sub);
        if dir.is_dir() {
            walk(&dir, layer, &mut out)?;
        }
    }
    Ok(out)
}

/// The engine's numbering of a map's objects when it loads the map into a
/// world whose objects hold `taken` ids, `next` its next free id: roots in
/// elevation and file order, each followed by its inventory, depth first;
/// an id of 0 or already taken gets the lowest free id from `next` on.
/// Map id to engine id, for the ids that change.
pub fn engine_ids(
    roots: &[Vec<(u32, Vec<u32>)>],
    taken: &BTreeSet<u32>,
    next: u32,
) -> BTreeMap<u32, u32> {
    let mut used = taken.clone();
    let mut next = next;
    let mut out = BTreeMap::new();
    let mut take = |id: u32, used: &mut BTreeSet<u32>, next: &mut u32| {
        let engine = if id == 0 || used.contains(&id) {
            while used.contains(next) {
                *next = next.saturating_add(1);
            }
            let fresh = *next;
            *next = next.saturating_add(1);
            fresh
        } else {
            id
        };
        used.insert(engine);
        if engine != id {
            out.insert(id, engine);
        }
    };
    for elevation in roots {
        for (root, children) in elevation {
            take(*root, &mut used, &mut next);
            for child in children {
                take(*child, &mut used, &mut next);
            }
        }
    }
    out
}

/// A map object's id and its inventory's ids, depth first.
fn tree_ids(o: &vault_formats::map::MapObject, out: &mut Vec<u32>) {
    for child in &o.inventory {
        out.push(child.object.id);
        tree_ids(&child.object, out);
    }
}

/// What the layer's written maps say: every exit grid, per map its engine
/// ids when it is the first map loaded, per map and elevation the hexes
/// blocking objects stand on, and the objects' programs.
#[derive(Default)]
struct WrittenMaps {
    exits: Vec<IndexExit>,
    ids: BTreeMap<String, BTreeMap<u32, u32>>,
    occupied: BTreeMap<(String, u8), BTreeSet<i32>>,
    /// Per map stem and object id, the object's script list index.
    programs: BTreeMap<(String, u32), i32>,
}

fn read_maps(layer: &Path, f2: &Path, maps: &[IndexMap]) -> Result<WrittenMaps, String> {
    let open = |p: &Path| Dat2Archive::open(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut masters = vec![Arc::new(open(&f2.join("master.dat"))?)];
    let patch = f2.join("patch000.dat");
    if patch.is_file() {
        masters.push(Arc::new(open(&patch)?));
    }
    let critter = Arc::new(open(&f2.join("critter.dat"))?);
    let base = Dat2Provider::new(None, masters, Some(critter));
    let tree = MemoryDir::new(layer_files(layer)?).map_err(|e| e.to_string())?;
    let vfs = LayeredVfs::new(Arc::new(base), vec![ModLayer::from_tree("layer", tree)]);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let stem_of = |number: i32| {
        maps.iter()
            .find(|m| i64::from(m.number) == i64::from(number))
            .map(|m| m.stem.clone())
    };
    let WrittenMaps {
        exits: mut out,
        mut ids,
        mut occupied,
        mut programs,
    } = WrittenMaps::default();
    for m in maps {
        let path = layer.join(&m.file);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2)
            .map_err(|e| format!("{}: {e}", m.file))?;
        {
            // After the new game the world holds the player, object 1.
            let roots: Vec<Vec<(u32, Vec<u32>)>> = map
                .objects
                .elevations
                .iter()
                .map(|objects| {
                    objects
                        .iter()
                        .map(|o| {
                            let mut children = Vec::new();
                            tree_ids(o, &mut children);
                            (o.id, children)
                        })
                        .collect()
                })
                .collect();
            let changed = engine_ids(&roots, &[1].into_iter().collect(), 2);
            if !changed.is_empty() {
                ids.insert(m.stem.clone(), changed);
            }
        }
        for (elevation, objects) in map.objects.elevations.iter().enumerate() {
            for o in objects {
                if o.script_id != -1 {
                    programs.insert((m.stem.clone(), o.id), o.cached_script_file);
                }
                let ObjectState::Other {
                    detail:
                        ObjectDetail::ExitGrid {
                            map: to,
                            hex,
                            elevation: to_elevation,
                            ..
                        },
                    ..
                } = &o.state
                else {
                    let open = BasicFlags(BasicFlags::FLAT.0 | BasicFlags::NONBLOCKING.0);
                    if let Some(at) = o.hex
                        && o.flags.0 & open.0 == 0
                    {
                        occupied
                            .entry((m.stem.clone(), elevation as u8))
                            .or_default()
                            .insert(at);
                    }
                    continue;
                };
                let Some(at) = o.hex else { continue };
                out.push(IndexExit {
                    map: m.stem.clone(),
                    elevation: elevation as u8,
                    hex: at,
                    to_map: *to,
                    to_stem: stem_of(*to),
                    to_hex: *hex,
                    to_elevation: *to_elevation,
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.map, a.elevation, a.hex).cmp(&(&b.map, b.elevation, b.hex)));
    Ok(WrittenMaps {
        exits: out,
        ids,
        occupied,
        programs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weapon_without_a_second_mode_is_known_by_its_prototype() {
        let pro = |kind: u32, flags: u32| {
            let mut b = vec![0; 122];
            b[..4].copy_from_slice(&534u32.to_be_bytes());
            b[24..28].copy_from_slice(&flags.to_be_bytes());
            b[32..36].copy_from_slice(&kind.to_be_bytes());
            b
        };
        assert_eq!(one_mode(&pro(3, 0x206)), Some(534));
        // A burst, an item that is no weapon, half a file.
        assert_eq!(one_mode(&pro(3, 0x276)), None);
        assert_eq!(one_mode(&pro(5, 0)), None);
        assert_eq!(one_mode(&pro(3, 6)[..30]), None);
    }

    #[test]
    fn the_gam_lines_parse_in_order() {
        let text = "// c\n//MAP_GLOBAL_VARS:\nGAME_GLOBAL_VARS:\nGVAR_A :=0; // (0)\nGVAR_B := -3;\nMF_QUEST_Q1_STAGE = 0;\nMF_QUEST_Q1_DONE0 = 0;\nMF_QUEST_Q1_FLAGS = 9;\n";
        let g = parse_gam(text);
        assert_eq!(
            g,
            vec![
                ("GVAR_A".to_owned(), 0),
                ("GVAR_B".to_owned(), -3),
                ("MF_QUEST_Q1_STAGE".to_owned(), 0),
                ("MF_QUEST_Q1_DONE0".to_owned(), 0),
                ("MF_QUEST_Q1_FLAGS".to_owned(), 9),
            ]
        );
        let globals: BTreeMap<String, IndexGlobal> = g
            .into_iter()
            .enumerate()
            .map(|(k, (n, v))| {
                (
                    n,
                    IndexGlobal {
                        index: k as u32,
                        initial: v,
                    },
                )
            })
            .collect();
        let quests = quests_of(&globals);
        let q = &quests["Q1"];
        assert_eq!(
            (q.stage, q.flags, q.done.clone()),
            (Some(2), Some(4), vec![3])
        );
        let mut q = q.clone();
        q.stages = vec![10, 20, 40];
        assert_eq!(q.done_bit(40), Some((3, 2)));
        assert_eq!(q.done_bit(30), None);
    }

    #[test]
    fn the_engines_renumbering_is_predicted() {
        // Ids 1 to 3 after the player (1): each shifts by one.
        let roots = vec![
            vec![(1, vec![]), (2, vec![10]), (3, vec![])],
            vec![],
            vec![],
        ];
        let ids = engine_ids(&roots, &[1].into_iter().collect(), 2);
        assert_eq!(ids, [(1, 2), (2, 3), (3, 4)].into_iter().collect());
        // Ids far from the engine's own are kept.
        let roots = vec![vec![(1 << 20, vec![(1 << 20) + 1])], vec![], vec![]];
        assert!(engine_ids(&roots, &[1].into_iter().collect(), 2).is_empty());
    }

    #[test]
    fn city_entrances_and_lookup_names_parse() {
        let city = "[Area 00]\nentrance_0=On,1,2,Other,0,100,0\n[Area 01]\narea_name=Town\nentrance_0=On,10,20,Town Entrance,0,20100,3\nentrance_1=Off,1,1,Hidden,0,1,0\nentrance_2=On,5,6,Clinic,1,18000,0\n";
        let e = parse_city_entrances(city);
        assert_eq!(
            e,
            vec![
                (0, "Town Entrance".to_owned(), 0, 20100),
                (2, "Clinic".to_owned(), 1, 18000)
            ]
        );
        let maps = "[Map 000]\nlookup_name=Town Entrance\nmap_name=TOWN.MAP\n[Map 001]\nlookup_name=Clinic\nmap_name=clinic.map ; c\n";
        let names = parse_lookup_names(maps);
        assert_eq!(names["Clinic"], "clinic");
        assert_eq!(names["Town Entrance"], "town");
    }

    #[test]
    fn city_areas_parse_and_resolve_by_number_name_and_marker() {
        let city = "[Area 00]                ; c\narea_name=Alpha\nstart_state=Off\nsize=Large\n\
                    entrance_0=On,1,2,Alpha Gate,-1,-1,3\nentrance_1=Off,3,4,Alpha Hut,0,200,0\n\
                    [Area 49]\narea_name=Town\nstart_state=On\nentrance_0=On,286,0,Town Plaza,0,19501,1\n";
        let areas = parse_city_areas(city);
        assert_eq!(areas.len(), 2);
        assert_eq!((areas[0].number, areas[0].name.as_str()), (0, "Alpha"));
        assert!(!areas[0].start_on && areas[1].start_on);
        // Without a `size` the engine's own default, else the size's radius.
        assert_eq!((areas[0].radius, areas[1].radius), (20, 13));
        assert_eq!(
            areas[0].entrances[1],
            (1, false, "Alpha Hut".to_owned(), 0, 200, true)
        );
        let mut index = StoryIndex {
            areas: areas
                .into_iter()
                .map(|a| IndexArea {
                    number: a.number,
                    name: a.name,
                    start_known: a.start_on,
                    radius: a.radius,
                    entrances: a
                        .entrances
                        .into_iter()
                        .map(
                            |(index, on, label, elevation, hex, marker)| IndexAreaEntrance {
                                index,
                                on,
                                label,
                                map: None,
                                elevation,
                                hex,
                                marker,
                                found: false,
                            },
                        )
                        .collect(),
                    marker: None,
                    editor_id: None,
                })
                .collect(),
            ..StoryIndex::default()
        };
        use super::super::scenario::AreaRef;
        assert_eq!(index.area(&AreaRef::Number(49)).unwrap().name, "Town");
        assert_eq!(
            index
                .area(&AreaRef::Name("alpha".to_owned()))
                .unwrap()
                .number,
            0
        );
        assert!(
            index
                .area(&AreaRef::Number(7))
                .unwrap_err()
                .contains("not on the world map")
        );
        assert!(index.area(&AreaRef::Name("TownMarker".to_owned())).is_err());
        // The first entrance on, or the one asked for.
        let a = index.area(&AreaRef::Number(0)).unwrap();
        assert_eq!(a.entrance(None).unwrap().index, 0);
        assert_eq!(a.entrance(Some(1)).unwrap().label, "Alpha Hut");
        assert!(a.entrance(Some(5)).is_none());
        // world-areas.json names the areas after their markers.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WORLD_AREAS);
        std::fs::write(
            &path,
            r#"{"schema_version": 1, "areas": [{"area": 49, "name": "Town",
                "marker": "test.esm:00abcd", "editor_id": "TownMarker", "worldspace": "W",
                "kind": "town", "maps": ["town"], "entrances": [], "world_xy": [0, 0],
                "map_xy": [1, 2], "start_known": true}]}"#,
        )
        .unwrap();
        index.read_world_areas(&path).unwrap();
        for name in ["TownMarker", "editor:townmarker", "TEST.esm:00ABCD"] {
            assert_eq!(
                index.area(&AreaRef::Name(name.to_owned())).unwrap().number,
                49,
                "{name}"
            );
        }
        std::fs::write(&path, r#"{"schema_version": 1, "areas": [{"area": 77}]}"#).unwrap();
        assert!(
            index
                .read_world_areas(&path)
                .unwrap_err()
                .contains("not in data/city.txt")
        );
    }

    /// An entrance off at the start is taken only when the build says where
    /// the player finds it; its marker is behind those always shown.
    #[test]
    fn an_entrance_found_on_the_way_has_a_marker() {
        let entrance = |index: usize, on: bool| IndexAreaEntrance {
            index,
            on,
            label: format!("E{index}"),
            map: None,
            elevation: 0,
            hex: 20100,
            marker: true,
            found: false,
        };
        let mut index = StoryIndex {
            areas: vec![IndexArea {
                number: 49,
                name: "Town".to_owned(),
                start_known: true,
                radius: 7,
                entrances: vec![entrance(0, true), entrance(1, true), entrance(2, false)],
                marker: None,
                editor_id: None,
            }],
            ..StoryIndex::default()
        };
        let why = index.areas[0].marker_of(2).unwrap_err();
        assert!(why.contains("Off at the start"), "{why}");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WORLD_AREAS);
        let text = r#"{"schema_version": 1, "areas": [{"area": 49, "entrances": [
            {"index": 0}, {"index": 2, "found_on": "yard"}]}]}"#;
        std::fs::write(&path, text).unwrap();
        index.read_world_areas(&path).unwrap();
        assert_eq!(index.areas[0].marker_of(2), Ok(2));
        assert_eq!(index.areas[0].marker_of(1), Ok(1));
    }

    #[test]
    fn readers_resolve_labels_only_when_the_number_is_certain() {
        let toml = "kind = \"terminal\"\n[[entry]]\nid = \"i1\"\ntext = 105\naction = \"result\"\n[[entry]]\nid = \"i2\"\ntext = 106\naction = \"page\"\n[[entry]]\nid = \"i3\"\ntext = 107\ncondition_gvar = 4\ncondition_min = 1\n[[entry]]\nid = \"i4\"\ntext = 108\n";
        let msg = "{105}{}{Residents}\n{106}{}{Visitors}\n{107}{}{Tabs}\n{108}{}{Exit}\n";
        let r = parse_reader("r1-1", toml, Some(msg)).unwrap();
        assert_eq!(r.entries.len(), 4);
        assert!(r.entries[2].conditional);
        let index = StoryIndex {
            readers: vec![r],
            ..StoryIndex::default()
        };
        assert_eq!(
            index.reader_entry("visitors").unwrap(),
            ("r1-1".to_owned(), 2)
        );
        assert!(
            index
                .reader_entry("Exit")
                .unwrap_err()
                .contains("conditional")
        );
        assert!(index.reader_entry("Nothing").is_err());
    }

    #[test]
    fn a_reader_file_says_its_skill_lock() {
        let with = "kind = \"terminal\"\nlock_skill = 12\nunlocked_gvar = 700\nattempts = 4\n";
        let lock = parse_reader("r1-1", with, None).unwrap().lock.unwrap();
        assert_eq!((lock.skill, lock.unlocked, lock.attempts), (12, 700, 4));
        let short = "kind = \"terminal\"\nlock_skill = 12\nunlocked_gvar = 700\n";
        let lock = parse_reader("r1-1", short, None).unwrap().lock.unwrap();
        assert_eq!(lock.attempts, DEFAULT_ATTEMPTS);
        let open = parse_reader("r1-1", "kind = \"terminal\"\n", None).unwrap();
        assert_eq!(open.lock, None);
    }
}
