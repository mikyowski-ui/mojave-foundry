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
//! - the town map entrances of the layer's `data/city.txt`;
//! - every reader of the layer (`data/readers/*.toml`) with its entries'
//!   labels and whether an entry is conditional.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexReaderEntry {
    /// One-based position in the reader's file.
    pub position: usize,
    pub id: String,
    pub label: String,
    /// Shown only while a global holds a value (`condition_gvar`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub conditional: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IndexReader {
    pub id: String,
    pub kind: String,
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
    pub readers: Vec<IndexReader>,
    /// Per map stem and elevation, the walkable hexes (not written).
    #[serde(skip)]
    pub walkable: BTreeMap<(String, u8), BTreeSet<i32>>,
    /// Per map, its object ids as the engine numbers them when the map is
    /// the first one loaded after the new game (map id to engine id; only
    /// those that differ): [`engine_ids`].
    pub first_load_ids: BTreeMap<String, BTreeMap<u32, u32>>,
    /// Notes on what could not be read (written).
    pub notes: Vec<String>,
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
            });
        }
    }
    Ok(IndexReader {
        id: id.to_owned(),
        kind,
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
        // Town map entrances.
        if let Ok(city) = read_text(layer.join("data").join("city.txt")) {
            let names = read_text(layer.join("data").join("maps.txt"))
                .map(|t| parse_lookup_names(&t))
                .unwrap_or_default();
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
            Ok((exits, ids)) => {
                out.exits = exits;
                out.first_load_ids = ids;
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
        let matches = |x: &IndexRef| {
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
        };
        let mut found: Vec<&IndexRef> = self.references.iter().filter(|x| matches(x)).collect();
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
    /// walkable neighbour; else a neighbour no placed object and no exit
    /// grid stands on (an object in a closed or blocked spot is reached
    /// from beside it, as a click from there would); else [`near_hex`].
    ///
    /// [`near_hex`]: StoryIndex::near_hex
    pub fn beside_hex(&self, map: &str, elevation: u8, hex: i32) -> Option<i32> {
        let open = self.walkable.get(&(map.to_owned(), elevation));
        let neighbours: Vec<i32> = (0..6u8)
            .filter_map(|o| HexGrid::neighbor(hex, o).ok().flatten())
            .collect();
        if let Some(h) = neighbours
            .iter()
            .copied()
            .filter(|h| open.is_some_and(|o| o.contains(h)))
            .min()
        {
            return Some(h);
        }
        let taken: BTreeSet<i32> = self
            .references
            .iter()
            .filter(|r| r.map.eq_ignore_ascii_case(map) && r.elevation == elevation)
            .map(|r| r.hex)
            .chain(
                self.exits
                    .iter()
                    .filter(|x| x.map.eq_ignore_ascii_case(map) && x.elevation == elevation)
                    .map(|x| x.hex),
            )
            .collect();
        neighbours
            .iter()
            .copied()
            .filter(|h| !taken.contains(h))
            .min()
            .or_else(|| self.near_hex(map, elevation, hex))
    }

    /// A walkable hex of `map` on `elevation` near `hex` (1 to 4 steps,
    /// nearest first, then lowest), not `hex` itself.
    pub fn near_hex(&self, map: &str, elevation: u8, hex: i32) -> Option<i32> {
        let open = self.walkable.get(&(map.to_owned(), elevation))?;
        let mut best: Option<(i32, i32)> = None;
        for &h in open {
            if h == hex {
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

/// Every exit grid of the layer's maps, and per map its engine ids when it
/// is the first map loaded.
type FirstLoadIds = BTreeMap<String, BTreeMap<u32, u32>>;
fn read_maps(
    layer: &Path,
    f2: &Path,
    maps: &[IndexMap],
) -> Result<(Vec<IndexExit>, FirstLoadIds), String> {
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
    let mut out = Vec::new();
    let mut ids = BTreeMap::new();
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
    Ok((out, ids))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
