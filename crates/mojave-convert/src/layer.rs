//! Layers: several maps in one mod layer, with interior storeys and
//! exterior levels as elevations, doors linked both ways and stairs as
//! paired exit grids (`map_builder::build_layer`, the builder's
//! `DESIGN-levels.md`).
//!
//! # The layer file
//!
//! `--slice <name>.layer.toml` names the slices built into one layer:
//!
//! ```toml
//! name = "super-duper-mart"     # the layer (report title); letters, digits, '-', '_'
//! start = "sdmart"              # the start map's stem (default: the first map)
//! with_interiors = false        # also every interior the exterior's doors lead to
//!
//! [all_maps]                    # slice keys laid over every map's slice
//! wire = true
//!
//! [[maps]]
//! slice = "super-duper-mart-exterior.toml"   # relative to this file, or a built-in name
//! map = "sdmart"                              # any slice key overrides the file's
//!
//! [[maps]]
//! slice = "super-duper-mart.toml"
//! map = "sdmartin"
//!
//! [[maps]]
//! interior = "SomeCellEditorId"  # no slice file: the first map's keys, as an interior
//! ```
//!
//! Every map's slice must be of one game, one plugin list and one
//! worldspace; extract, sprites and critters run once over their union
//! ([`LayerSpec::union_slice`]). An interior of a layer splits its storeys
//! (`storeys = "auto"` is its default there), an exterior its levels only
//! with `levels = "auto"`. `--with-interiors` on an exterior slice is a
//! layer of that slice with `with_interiors = true`.
//!
//! # The art budget
//!
//! One budget for the layer: every map and elevation is estimated
//! (`map_slicer::estimate`) and given its share of each list in proportion
//! to its demand (largest remainder); runs are sliced in map order, each
//! passing what it leaves unused to the next. Floor tiles likewise, by the
//! floor each elevation has, smallest first. A one-map, one-elevation layer
//! gets the whole budget.

use map_builder::arrival_exits::Ground;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use foundry_render::Projection;
use mir::{CellDoc, CellLocation, GroundSampler, MapWindow, Mir};
use quantize::PaletteMap;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::{ConvertError, Inputs, SliceSpec};
use crate::map::{
    self, Budgets, DeclutterChoice, InteriorScene, MapFeatures, MapSummary, OpenHexes, OpenPolicy,
    Person, PersonSkip, io, stage,
};

mod arrivals;
mod beyond;
mod boxes;
mod edge;
mod further;
mod hatches;
mod hub;

/// A layer file's name ends so.
pub const LAYER_SUFFIX: &str = ".layer.toml";

/// The layer's `[sim_options]` table as the map stage leaves it for the
/// `sim` stage, in the output directory (spec 10.3).
pub const SIM_OPTIONS_FILE: &str = "sim-options.toml";

/// Checks a `[sim_options]` table: every key is a `SimConfig` field and
/// the table reads as one.
fn check_sim_options(table: &toml::Table) -> Result<(), String> {
    // The defaults' table, and the optional fields it leaves out.
    let probe = transpile::ir::SimConfig {
        units_per_hex: Some(70.0),
        units_per_hex_maps: [("map".to_owned(), 70.0)].into_iter().collect(),
        ..transpile::ir::SimConfig::default()
    };
    let known = toml::Table::try_from(probe).map_err(|e| format!("sim_options: {e}"))?;
    if let Some(unknown) = table.keys().find(|k| !known.contains_key(*k)) {
        let mut keys: Vec<&String> = known.keys().collect();
        keys.sort();
        return Err(format!(
            "sim_options: unknown key {unknown:?} (known: {})",
            keys.iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    toml::Value::Table(table.clone())
        .try_into::<transpile::ir::SimConfig>()
        .map(|_| ())
        .map_err(|e| format!("sim_options: {e}"))
}

/// The layer file's text without its `[sim_options]` table (from its
/// header to the next table header, and the blank lines just before it),
/// so that a simulation option does not rebuild the maps: a file with the
/// table at its end has the key of the same file without it. The
/// `[readability]` tables (top level, `[all_maps.readability]`,
/// `[maps.readability]`) are left out the same way: each map's effective
/// dials are in its own key when they differ from the defaults.
fn without_sim_options(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let head = line.trim_start();
        // A one-line `render_target = ...` is left out like the tables: the
        // effective target is in each map's own key when it is not `tiles`.
        if !skipping
            && head
                .strip_prefix("render_target")
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        {
            continue;
        }
        if head.starts_with('[') {
            skipping = [
                "[sim_options]",
                "[readability]",
                "[all_maps.readability]",
                "[maps.readability]",
                "[backdrop]",
                "[all_maps.backdrop]",
                "[maps.backdrop]",
                "[routes]",
                "[all_maps.routes]",
                "[maps.routes]",
            ]
            .iter()
            .any(|t| head.starts_with(t));
            if skipping {
                while out.ends_with("\n\n") {
                    out.pop();
                }
            }
        }
        if !skipping {
            out.push_str(line);
        }
    }
    out
}

/// From how many hexes on a piece of ground cut off from the main one is
/// named at the head of the report (contracts 14.96).
const LARGE_PIECE: usize = 500;

/// The large pieces of ground of every map of a built layer that somebody
/// stands on and that neither the main ground nor a link leads to, largest
/// first.
fn layer_pieces(built: &map_builder::BuiltLayer) -> Vec<String> {
    let mut out = Vec::new();
    for map in &built.maps {
        for (e, walkable) in map.elevations.iter().zip(&map.walkable) {
            let people: Vec<(&str, i32)> = map
                .objects
                .iter()
                .filter(|o| o.elevation == e.elevation && o.pid >> 24 == 1)
                .map(|o| (o.reference.as_str(), o.hex))
                .collect();
            let mut entered: Vec<i32> = e.arrivals.iter().map(|(_, hex, _)| *hex).collect();
            entered.extend(
                e.components
                    .main
                    .and_then(|m| e.components.first_hexes.get(m)),
            );
            let place = format!("`{}` elevation {}", map.file, e.elevation);
            out.extend(large_pieces(&place, walkable, &entered, &people));
        }
    }
    out.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.cmp(y)));
    out.into_iter().map(|(_, said)| said).collect()
}

/// The pieces of one floor of at least [`LARGE_PIECE`] hexes with somebody
/// of `people` on them and none of the hexes `entered` (one of the main
/// ground, and where links arrive), with their sizes.
fn large_pieces(
    place: &str,
    walkable: &[bool],
    entered: &[i32],
    people: &[(&str, i32)],
) -> Vec<(usize, String)> {
    let pieces = map_builder::islands::components(|h| walkable[h as usize]);
    let reached: BTreeSet<usize> = entered.iter().filter_map(|h| pieces.around(*h)).collect();
    let mut out = Vec::new();
    for (id, &size) in pieces.sizes().iter().enumerate() {
        if size < LARGE_PIECE || reached.contains(&id) {
            continue;
        }
        let on: BTreeSet<&str> = people
            .iter()
            .filter(|(_, hex)| pieces.around(*hex) == Some(id))
            .map(|(reference, _)| *reference)
            .collect();
        if on.is_empty() {
            continue;
        }
        let named: Vec<&str> = on.iter().copied().take(6).collect();
        let more = if on.len() > named.len() {
            format!(" and {} more", on.len() - named.len())
        } else {
            String::new()
        };
        let first = pieces.first_hex(id).unwrap_or_default();
        out.push((
            size,
            format!(
                "{place}: {size} hexes at {first}, with {}{more}",
                named.join(", ")
            ),
        ));
    }
    out
}

/// Bumped whenever a layer's output for the same inputs would change.
const LAYER_VERSION: &str = "layer-133";

/// Whether `name` (a `--slice` argument) names a layer file.
pub fn is_layer_file(name: &str) -> bool {
    name.ends_with(LAYER_SUFFIX)
}

/// One map of a layer: its slice (the file's keys under the layer's).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerMap {
    pub slice: SliceSpec,
    /// Added by `with_interiors`, not named in the file.
    pub automatic: bool,
    /// Per-map `hub = true` (rendered whole-world hub area).
    pub hub: bool,
    /// Per-map `[maps.hub_options]`.
    pub hub_options: hub::HubOptions,
    /// Whole-world rendered slice (with `render_target = "backdrop"` and its
    /// defaults applied); kept separate from `slice` so `--logic-only` world
    /// builds remain pure Target A.
    rendered_slice: Option<SliceSpec>,
}

/// A resolved layer file (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerSpec {
    pub name: String,
    /// The start map's stem; `None`: the first map.
    pub start: Option<String>,
    /// Add every interior the first exterior's doors lead to.
    pub with_interiors: bool,
    /// `close_unreached = true`: what no walk from the start map's entrance
    /// reaches through the layer's links is closed and reported
    /// (`map_builder::LayerOptions::close_unreached`), except a component a
    /// person stands on. Default on.
    pub close_unreached: bool,
    /// `presence_copies = true` (spec 7.6): a named actor whose AI packages
    /// take it to another map of the layer gets a hidden copy there, on
    /// the walkable hex nearest the package's location, marked in the
    /// placement index as a copy of the original. Default off.
    pub presence_copies: bool,
    /// `sim = true` (task T9): `all` runs the simulation stage after the
    /// map stage. Default off.
    pub sim: bool,
    /// `[sim_options]`: the simulation stage's build options
    /// (`transpile::ir::SimConfig`, its keys checked here). The map stage
    /// writes the table to `<out>/sim-options.toml` ([`SIM_OPTIONS_FILE`]),
    /// where the `sim` stage reads it; it is not part of the map stage's
    /// key. `None`: no table.
    pub sim_options: Option<toml::Table>,
    /// `hub = true` (the town-map hub spike, `hub`): the start map's
    /// upper levels are sealed, their doors become entrances of a city
    /// added to `data/city.txt` with a town picture, and every exit into
    /// them opens the town map. Default off: nothing changes.
    pub hub: bool,
    /// `[hub]` options of a hub layer (`hub::HubOptions`).
    pub hub_options: hub::HubOptions,
    pub maps: Vec<LayerMap>,
    /// A whole-world layer (`world = "<plan file>"`, `crate::world`): the
    /// plan file's text. Its maps may be of any worldspaces; the extract
    /// reads every map's window and interior (`mir::extract_world`), and
    /// the map stage writes the world's city table (`crate::world::finish`).
    pub world: Option<String>,
    /// The first exterior's slice as a table, and the `[all_maps]` keys:
    /// what an automatic interior is made from.
    base: Option<toml::Table>,
    all_maps: toml::Table,
    /// The file's own text (hashed into the map stage's key), empty for a
    /// layer made from one slice.
    source: String,
}

fn on() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerFile {
    name: String,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    with_interiors: bool,
    #[serde(default = "on")]
    close_unreached: bool,
    #[serde(default)]
    presence_copies: bool,
    #[serde(default)]
    sim: bool,
    #[serde(default)]
    sim_options: Option<toml::Table>,
    #[serde(default)]
    hub: bool,
    /// `[hub]`: the hub's options (`hub::HubOptions`).
    #[serde(default, rename = "hub_options")]
    hub_table: Option<hub::HubOptions>,
    #[serde(default)]
    all_maps: toml::Table,
    #[serde(default)]
    maps: Vec<toml::Table>,
    /// `[readability]` at the top level: laid under every map's own slice
    /// keys (`[all_maps]` and a `[[maps]]` entry's go over them).
    #[serde(default)]
    readability: Option<toml::Table>,
    /// `render_target` and `[backdrop]` at the top level: laid under every
    /// map's own keys, as `[readability]` is (`crate::target_b`).
    #[serde(default)]
    render_target: Option<toml::Value>,
    #[serde(default)]
    backdrop: Option<toml::Table>,
    /// `[routes]` at the top level, laid under every map's own keys.
    #[serde(default)]
    routes: Option<toml::Table>,
    /// `world = "<plan file>"`: a whole-world layer (`crate::world`), its
    /// maps written out in full, of any worldspaces.
    #[serde(default)]
    world: Option<String>,
}

/// Keys of an exterior slice an interior made from it does not take.
const EXTERIOR_ONLY: &[&str] = &[
    "map_center",
    "levels",
    "navmesh_only",
    "vertex_color_floor",
    "entrance",
    "map",
    "name",
    "interior",
    "districts",
    "split",
    "district_margin_hexes",
];

pub(crate) fn slice_table(slice: &SliceSpec) -> toml::Table {
    toml::from_str(&slice.to_toml()).expect("a slice spec serialises to a table")
}

fn merge(base: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

fn parse_slice(table: &toml::Table) -> Result<SliceSpec, String> {
    let text = toml::to_string(table).map_err(|e| e.to_string())?;
    SliceSpec::from_toml(&text)
}

/// A map stem from a cell's editor id: lowercase letters and digits, the
/// worldspace's name (less a trailing `world`) dropped from its head, at
/// most eight characters; a stem already taken gets two digits.
pub fn auto_stem(editor_id: &str, worldspace: &str, taken: &BTreeSet<String>) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let id = clean(editor_id);
    let world = clean(worldspace);
    let world = world.strip_suffix("world").unwrap_or(&world).to_owned();
    let body = match id.strip_prefix(&world) {
        Some(rest) if !world.is_empty() && rest.len() >= 3 => rest.to_owned(),
        _ => id.clone(),
    };
    let body = if body.is_empty() {
        "room".to_owned()
    } else {
        body
    };
    let first: String = body.chars().take(8).collect();
    if !taken.contains(&first) {
        return first;
    }
    let head: String = body.chars().take(6).collect();
    (2..100)
        .map(|n| format!("{head}{n:02}"))
        .find(|s| !taken.contains(s))
        .unwrap_or(first)
}

impl LayerSpec {
    /// Reads a layer file; slice files are found relative to it.
    pub fn load(path: &Path) -> Result<Self, ConvertError> {
        let text = std::fs::read_to_string(path).map_err(io(path))?;
        Self::from_toml(&text, path.parent().unwrap_or(Path::new("."))).map_err(|reason| {
            ConvertError::Slice {
                name: path.display().to_string(),
                reason,
            }
        })
    }

    /// Parses a layer file whose slice paths are relative to `dir`.
    pub fn from_toml(text: &str, dir: &Path) -> Result<Self, String> {
        let file: LayerFile = toml::from_str(text).map_err(|e| e.to_string())?;
        if file.name.is_empty()
            || !file
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("name must be letters, digits, '-' or '_'".to_owned());
        }
        if file.maps.is_empty() && !file.with_interiors {
            return Err("a layer needs at least one [[maps]] entry".to_owned());
        }
        let mut maps = Vec::new();
        let mut base: Option<toml::Table> = None;
        for (n, entry) in file.maps.iter().enumerate() {
            let context = |e: String| format!("maps[{n}]: {e}");
            let mut over = entry.clone();
            let slice_name = over.remove("slice");
            let mut table = match slice_name {
                // A world layer's maps are written out in full.
                None if file.world.is_some() => toml::Table::new(),
                Some(toml::Value::String(name)) => {
                    if let Some(preset) = SliceSpec::preset(&name) {
                        slice_table(&preset)
                    } else {
                        let path: PathBuf = dir.join(&name);
                        let text = std::fs::read_to_string(&path)
                            .map_err(|e| context(format!("{}: {e}", path.display())))?;
                        toml::from_str::<toml::Table>(&text)
                            .map_err(|e| context(format!("{}: {e}", path.display())))?
                    }
                }
                Some(_) => return Err(context("slice must be a file name".to_owned())),
                None => {
                    let Some(toml::Value::String(id)) = over.get("interior").cloned() else {
                        return Err(context(
                            "give slice = \"<file>\", or interior = \"<editor id>\" after an \
                             exterior map"
                                .to_owned(),
                        ));
                    };
                    let Some(base) = &base else {
                        return Err(context(
                            "an interior without a slice file takes the keys of an exterior \
                             map listed before it"
                                .to_owned(),
                        ));
                    };
                    interior_table(base, &id)
                }
            };
            if let Some(readability) = &file.readability {
                let mut under = toml::Table::new();
                under.insert(
                    "readability".into(),
                    toml::Value::Table(readability.clone()),
                );
                merge(&mut under, &table);
                table = under;
            }
            // Target B's top-level keys sit under the map's own, as above.
            for (key, value) in [
                ("render_target", file.render_target.clone()),
                ("backdrop", file.backdrop.clone().map(toml::Value::Table)),
                ("routes", file.routes.clone().map(toml::Value::Table)),
            ] {
                if let Some(value) = value {
                    let mut under = toml::Table::new();
                    under.insert(key.into(), value);
                    merge(&mut under, &table);
                    table = under;
                }
            }
            let map_hub = over
                .remove("hub")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let map_hub_options = match over.remove("hub_options") {
                Some(v) => {
                    let parsed: hub::HubOptions = v
                        .try_into()
                        .map_err(|e: toml::de::Error| context(format!("hub_options: {e}")))?;
                    hub::with_override(parsed).map_err(context)?
                }
                None => hub::HubOptions::default(),
            };
            merge(&mut table, &file.all_maps);
            merge(&mut table, &over);
            if !table.contains_key("interior") && base.is_none() {
                base = Some(table.clone());
            }
            if table.contains_key("interior") && !table.contains_key("storeys") {
                table.insert("storeys".into(), toml::Value::String("auto".into()));
            }
            let (slice, rendered_slice) = if file.world.is_some()
                && table.get("render_target").and_then(|v| v.as_str()) == Some("backdrop")
            {
                let mut rendered_table = table.clone();
                backdrop_map_defaults(&mut rendered_table);
                let rendered = parse_slice(&rendered_table).map_err(context)?;
                for key in ["render_target", "backdrop", "routes"] {
                    table.remove(key);
                }
                let logic = parse_slice(&table).map_err(context)?;
                (logic, Some(rendered))
            } else {
                backdrop_map_defaults(&mut table);
                (parse_slice(&table).map_err(context)?, None)
            };
            maps.push(LayerMap {
                slice,
                automatic: false,
                hub: map_hub,
                hub_options: map_hub_options,
                rendered_slice,
            });
        }
        if file.with_interiors && base.is_none() {
            return Err("with_interiors needs an exterior map".to_owned());
        }
        if let Some(table) = &file.sim_options {
            check_sim_options(table)?;
        }
        let world = match &file.world {
            Some(name) => {
                let path = dir.join(name);
                Some(
                    std::fs::read_to_string(&path)
                        .map_err(|e| format!("world: {}: {e}", path.display()))?,
                )
            }
            None => None,
        };
        let mut source = without_sim_options(text);
        if let Some(plan) = &world {
            source.push_str("\n# world plan\n");
            source.push_str(plan);
        }
        let spec = Self {
            name: file.name,
            start: file.start,
            with_interiors: file.with_interiors,
            close_unreached: file.close_unreached,
            presence_copies: file.presence_copies,
            sim: file.sim,
            sim_options: file.sim_options,
            hub: file.hub,
            hub_options: hub::with_override(file.hub_table.unwrap_or_default())?,
            maps,
            world,
            base,
            all_maps: file.all_maps,
            source,
        };
        spec.validate()?;
        Ok(spec)
    }

    /// The exterior `slice` with every interior its doors lead to.
    pub fn with_interiors_of(slice: &SliceSpec) -> Self {
        Self {
            name: slice.name.clone(),
            start: None,
            with_interiors: true,
            close_unreached: slice.close_unreached.unwrap_or(true),
            presence_copies: false,
            sim: slice.sim.unwrap_or(false),
            sim_options: None,
            hub: false,
            hub_options: hub::HubOptions::default(),
            maps: vec![LayerMap {
                slice: slice.clone(),
                automatic: false,
                hub: false,
                hub_options: hub::HubOptions::default(),
                rendered_slice: None,
            }],
            world: None,
            base: Some(slice_table(slice)),
            all_maps: toml::Table::new(),
            source: String::new(),
        }
    }

    /// One slice as a layer of one map (its storeys or levels split).
    pub fn single(slice: &SliceSpec) -> Self {
        Self {
            name: slice.name.clone(),
            start: None,
            with_interiors: false,
            close_unreached: slice.close_unreached.unwrap_or(true),
            presence_copies: false,
            sim: slice.sim.unwrap_or(false),
            sim_options: None,
            hub: false,
            hub_options: hub::HubOptions::default(),
            maps: vec![LayerMap {
                slice: slice.clone(),
                automatic: false,
                hub: false,
                hub_options: hub::HubOptions::default(),
                rendered_slice: None,
            }],
            world: None,
            base: None,
            all_maps: toml::Table::new(),
            source: String::new(),
        }
    }

    fn validate(&self) -> Result<(), String> {
        let mut stems = BTreeSet::new();
        let first = self.maps.first().map(|m| &m.slice);
        for map in &self.maps {
            let stem = map.slice.map_stem();
            if !stems.insert(stem.clone()) {
                return Err(format!(
                    "two maps share the stem {stem:?}; give one a map = \"...\" key"
                ));
            }
            if let Some(first) = first {
                if map.slice.stated_game() != first.stated_game() {
                    return Err(format!(
                        "map {stem} is of another game than {}",
                        first.map_stem()
                    ));
                }
                if map.slice.plugins != first.plugins {
                    return Err(format!(
                        "map {stem}'s plugins differ from {}'s",
                        first.map_stem()
                    ));
                }
                if self.world.is_none()
                    && !map.slice.worldspace.eq_ignore_ascii_case(&first.worldspace)
                {
                    return Err(format!(
                        "map {stem} is of worldspace {}, {} of {}: one extract serves a layer",
                        map.slice.worldspace,
                        first.map_stem(),
                        first.worldspace
                    ));
                }
            }
        }
        // District stems: unique in the layer, and not another map's own.
        let mut district_stems: BTreeSet<&str> = BTreeSet::new();
        for map in &self.maps {
            let own = map.slice.map_stem();
            for district in map.slice.districts.iter().flatten() {
                let stem = district.map.as_str();
                if stem != own && stems.contains(stem) {
                    return Err(format!(
                        "district {stem:?} of map {own} is the stem of another map of the layer"
                    ));
                }
                if !district_stems.insert(stem) {
                    return Err(format!(
                        "district {stem:?} is listed twice in the layer (map {own}); district stems are unique in the layer"
                    ));
                }
            }
        }
        if let Some(start) = &self.start
            && !stems.contains(start)
            && !self.with_interiors
        {
            return Err(format!("start = {start:?} names no map of the layer"));
        }
        Ok(())
    }

    /// The slice extract, sprites and critters run over: the first map's
    /// game, plugins, worldspace and critter keys; the union of every map's
    /// cells; the deepest interior depth; loot on when any map has it.
    pub fn union_slice(&self) -> SliceSpec {
        let first = &self.maps[0].slice;
        let mut x = first.x;
        let mut y = first.y;
        let mut depth = first.interior_depth.max(1);
        let mut loot = first.loot;
        for map in &self.maps[1..] {
            x = [x[0].min(map.slice.x[0]), x[1].max(map.slice.x[1])];
            y = [y[0].min(map.slice.y[0]), y[1].max(map.slice.y[1])];
            depth = depth.max(map.slice.interior_depth);
            if map.slice.loot == Some(true) {
                loot = Some(true);
            }
        }
        SliceSpec {
            name: self.name.clone(),
            game: first.stated_game(),
            worldspace: first.worldspace.clone(),
            plugins: first.plugins.clone(),
            x,
            y,
            interior_depth: depth,
            loot,
            animations: first.animations.clone(),
            deaths: first.deaths.clone(),
            stride: first.stride.clone(),
            figure_look: first.figure_look.clone(),
            hostile_packet: self.maps.iter().find_map(|m| m.slice.hostile_packet),
            ..SliceSpec::default()
        }
    }

    /// Every map, with the automatic interiors added (after extract: the
    /// first exterior's doors name them), the start map first.
    pub fn resolve(&self, inputs: &Inputs, mir: &Mir) -> Result<Vec<LayerMap>, ConvertError> {
        let mut maps = self.maps.clone();
        if self.with_interiors {
            let Some(exterior) = maps.iter().find(|m| !m.slice.is_interior()).cloned() else {
                return Err(stage("with_interiors needs an exterior map"));
            };
            let base = self
                .base
                .clone()
                .unwrap_or_else(|| slice_table(&exterior.slice));
            let listed: BTreeSet<String> = maps
                .iter()
                .filter_map(|m| m.slice.interior.as_deref())
                .map(str::to_ascii_lowercase)
                .collect();
            let mut taken: BTreeSet<String> = maps.iter().map(|m| m.slice.map_stem()).collect();
            let one = inputs.for_map(&exterior.slice);
            for id in door_interiors(&one, mir)? {
                if listed.contains(&id.to_ascii_lowercase()) {
                    continue;
                }
                let mut table = interior_table(&base, &id);
                merge(&mut table, &self.all_maps);
                let stem = auto_stem(&id, &exterior.slice.worldspace, &taken);
                taken.insert(stem.clone());
                table.insert("map".into(), toml::Value::String(stem));
                table
                    .entry("storeys")
                    .or_insert_with(|| toml::Value::String("auto".into()));
                backdrop_map_defaults(&mut table);
                let slice =
                    parse_slice(&table).map_err(|e| stage(format!("interior {id}: {e}")))?;
                maps.push(LayerMap {
                    slice,
                    automatic: true,
                    hub: false,
                    hub_options: hub::HubOptions::default(),
                    rendered_slice: None,
                });
            }
        }
        if self.world.is_some() {
            if inputs.logic_only {
                for m in &mut maps {
                    m.hub = false;
                    m.rendered_slice = None;
                }
            } else {
                for m in &mut maps {
                    if let Some(rs) = m.rendered_slice.take() {
                        m.slice = rs;
                    }
                }
            }
        }
        if let Some(start) = &self.start {
            let Some(at) = maps.iter().position(|m| &m.slice.map_stem() == start) else {
                return Err(stage(format!(
                    "start = {start:?} names no map of the layer"
                )));
            };
            let map = maps.remove(at);
            maps.insert(0, map);
        }
        Ok(maps)
    }
}

/// The interior spacing of the backdrop profile, source units per hex
/// (contracts 12.4, "Per-map spacing"); also the least an exterior's focus
/// fit takes.
pub const BACKDROP_INTERIOR_UNITS_PER_HEX: f64 = 56.0;
/// The most units per hex an exterior's focus fit takes: past it a person
/// is drawn too small against the ground to read.
pub const BACKDROP_MAX_UNITS_PER_HEX: f64 = 76.0;
/// The backdrop profile's interior cut and coverage (the keys the Megaton
/// and Super-Duper Mart layers set by hand before): footprints on, a hex
/// walkable when half of it is navmesh, the cut 150 units over the floor.
pub const BACKDROP_INTERIOR_CUT_HEIGHT: f64 = 150.0;
pub const BACKDROP_INTERIOR_COVERAGE: &str = "share:0.5";

/// The backdrop profile's map keys (contracts 12.4, "The backdrop
/// profile"), laid under a `[[maps]]` entry whose `render_target` is
/// `backdrop`: an interior gets `footprints`, `navmesh_coverage`,
/// `cut_height` and `units_per_hex` 56; an exterior `levels = "auto"`;
/// both `fit_view_border`. A key the entry sets wins; an exterior's
/// spacing is left to the focus fit (`focus_fit`).
fn backdrop_map_defaults(table: &mut toml::Table) {
    if table.get("render_target").and_then(|v| v.as_str()) != Some("backdrop") {
        return;
    }
    let interior = table.contains_key("interior");
    let mut put = |key: &str, value: toml::Value| {
        table.entry(key).or_insert(value);
    };
    if interior {
        put("footprints", toml::Value::Boolean(true));
        put(
            "navmesh_coverage",
            toml::Value::String(BACKDROP_INTERIOR_COVERAGE.into()),
        );
        put(
            "cut_height",
            toml::Value::Float(BACKDROP_INTERIOR_CUT_HEIGHT),
        );
    } else {
        put("levels", toml::Value::String("auto".into()));
    }
    let readability = table
        .entry("readability")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(r) = readability.as_table_mut() {
        r.entry("fit_view_border")
            .or_insert(toml::Value::Boolean(true));
        if interior {
            r.entry("units_per_hex")
                .or_insert(toml::Value::Float(BACKDROP_INTERIOR_UNITS_PER_HEX));
        }
    }
}

/// The table of an interior `id` made from an exterior's.
fn interior_table(base: &toml::Table, id: &str) -> toml::Table {
    let mut table = base.clone();
    for key in EXTERIOR_ONLY {
        table.remove(*key);
    }
    let name: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase();
    table.insert("name".into(), toml::Value::String(name));
    table.insert("interior".into(), toml::Value::String(id.to_owned()));
    table.insert("place_disabled".into(), toml::Value::Boolean(true));
    table
}

/// The interiors (editor ids) the exterior slice's window doors lead to,
/// in door form-key order, each once.
fn door_interiors(inputs: &Inputs, mir: &Mir) -> Result<Vec<String>, ConvertError> {
    // The window the map draws: turned and spread out by its readability
    // dials (a door they leave off leads to no interior of the layer).
    let readability = inputs.readability()?;
    let projection =
        Projection::new(&readability.map_calibration(&inputs.calibration)).map_err(stage)?;
    let yaw = readability.yaw(inputs.slice.center(), &inputs.calibration);
    let (window, _) = map::placed_window(inputs, mir, &readability, &projection, &yaw)?;
    let worldspace = inputs.slice.worldspace.to_ascii_lowercase();
    let (xs, ys) = crate::readability::source_window(&window, &yaw).cells(0);
    let mut doors: Vec<(String, mir::FormKey)> = Vec::new();
    for y in ys {
        for x in xs.clone() {
            let Some(doc) = mir.cell(&worldspace, x, y).map_err(stage)? else {
                continue;
            };
            for r in &doc.references {
                let [px, py] = yaw.apply_xy(r.transform.position[0], r.transform.position[1]);
                if !window.contains(px, py) || r.flags.deleted {
                    continue;
                }
                if let Some(cell) = r.teleport.as_ref().and_then(|t| t.cell.as_ref())
                    && matches!(cell.location, CellLocation::Interior)
                {
                    doors.push((r.form.to_string(), cell.form.clone()));
                }
            }
        }
    }
    doors.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, form) in doors {
        if let Some(doc) = mir.interior_by_form(&form).map_err(stage)?
            && let Some(id) = doc.editor_id
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    Ok(out)
}

/// Editor ids of the people a layer's maps place (its exterior windows,
/// with one cell of margin, and its interiors), and in a whole world of
/// those who come from elsewhere: what the critter stage renders above the
/// minimal level.
pub fn actor_ids(inputs: &Inputs, mir: &Mir) -> Result<Vec<String>, ConvertError> {
    let Some(layer) = inputs.layer_spec() else {
        return Ok(Vec::new());
    };
    let maps = layer.resolve(inputs, mir)?;
    let mut ids = BTreeSet::new();
    let mut standing: Vec<mir::Reference> = Vec::new();
    let mut taken: BTreeMap<String, CellDoc> = BTreeMap::new();
    let mut take = |doc: CellDoc| {
        for r in &doc.references {
            if matches!(
                r.base_kind.as_deref(),
                Some("NPC_" | "CREA" | "LVLN" | "LVLC")
            ) && let Some(id) = &r.base_editor_id
            {
                ids.insert(id.clone());
            }
        }
        standing.extend(doc.references.iter().cloned());
        taken.insert(doc.form.to_string(), doc);
    };
    for map in &maps {
        if let Some(id) = &map.slice.interior {
            if let Some(doc) = mir.interior(id).map_err(stage)? {
                take(doc);
            }
            continue;
        }
        let projection = Projection::new(&inputs.calibration).map_err(stage)?;
        let window = MapWindow::from_center(map.slice.center(), projection.tile_units());
        let worldspace = map.slice.worldspace.to_ascii_lowercase();
        let (xs, ys) = window.cells(1);
        for y in ys {
            for x in xs.clone() {
                if let Some(doc) = mir.cell(&worldspace, x, y).map_err(stage)? {
                    take(doc);
                }
            }
        }
    }
    if layer.world.is_some()
        && let Ok(records) = mir.records()
    {
        ids.extend(ids_made_by_scripts(&records, &standing)?);
        if layer.presence_copies {
            let away = cells_without(mir, |form| taken.contains_key(form))?;
            let built: Vec<CellDoc> = taken.into_values().collect();
            ids.extend(ids_from_elsewhere(&records, &built, &away)?);
        }
    }
    Ok(ids.into_iter().collect())
}

// --- Planning -------------------------------------------------------------

/// Where an elevation's ground comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Terrain {
    /// The worldspace's land (an exterior's ground level).
    Land,
    /// No land: only the slicer's baked floor, the rest blank.
    Blank(f32),
}

/// One elevation of one map: one slicer run and one terrain run.
struct Run {
    /// `"<stem> elevation <e>"` and what it is (`storey 1, floor z 174`).
    label: String,
    what: String,
    elevation: u8,
    references: Vec<mir::Reference>,
    /// The slicer's ground (anchors); `None`: the map's own sampler (an
    /// exterior's ground level). The builder's sampler is the map's.
    slicer_sampler: Option<GroundSampler>,
    slicer_config: map_slicer::SlicerConfig,
    terrain: Terrain,
    interior: Option<map_builder::InteriorBuild>,
    level: Option<map_builder::ExteriorLevel>,
    open: OpenHexes,
    /// Teleport doors whose placements stay doors here; `None`: every
    /// door. A door of another elevation is drawn as scenery.
    doors: Option<BTreeSet<String>>,
    /// A hub pocket's arrival corridor (`hub::arrival_cutaways`): the hexes
    /// from its arrival to its ways out; empty elsewhere.
    arrival_corridor: Vec<i32>,
    /// Floor squares this elevation is expected to draw (tile shares).
    tile_weight: usize,
    /// References baked as this level's deck.
    decks: usize,
    // Filled as the run goes.
    estimate: Option<map_slicer::BudgetReport>,
    budget: map_slicer::Budget,
    tile_cap: usize,
    sliced: Option<map_slicer::Sliced>,
    ground: Option<map_terrain::Ground>,
    squares: Vec<u16>,
    art: Vec<map_builder::ArtImage>,
    placements: Vec<map_builder::Placement>,
    doors_demoted: usize,
    /// The lower-level context this elevation draws (`lower_level_dim`);
    /// `None`: none, as before.
    context: Option<ContextPlan>,
    /// Target B: the ground as one image (instead of `ground`), and the
    /// finished elevation as composed and written (for the preview).
    ground_image: Option<map_terrain::GroundImage>,
    painted: Option<backdrop::Planes>,
    /// Target B with `under_floor`: the floor tiles under the fade pixels
    /// (`backdrop_stage::fade_floor`) and what building them did.
    under_floor: Option<map_builder::UnderFloor>,
    fade_floor: Option<map_terrain::FadeFloorReport>,
    /// Coherent routes: this elevation's threshold hexes (doors, the
    /// landings of the crossings kept).
    thresholds: Vec<i32>,
}

/// One elevation's lower-level context (`map_builder::context`), planned.
#[derive(Debug, Clone)]
struct ContextPlan {
    /// The run of the same map whose picture it shows.
    source: usize,
    /// The squares within the reach of its walkable hexes.
    squares: BTreeSet<i32>,
    /// Pixels the picture moves down the screen, and the height (storeys)
    /// it comes from, with what that height is.
    shift: i64,
    storeys: f64,
    from: String,
    /// Floor tiles the context may take ([`Readability::lower_level_tiles`],
    /// at most one per square), reserved from the layer's tile list.
    ///
    /// [`Readability::lower_level_tiles`]: crate::readability::Readability::lower_level_tiles
    tiles: usize,
    /// Filled by the ground pass: squares painted, opaque pixels.
    painted: usize,
    pixels: usize,
}

/// One map of the layer, planned.
struct MapRun {
    inputs: Inputs,
    stem: String,
    window: MapWindow,
    projection: Projection,
    worldspace: String,
    /// The builder's sampler (the worldspace's, or the flat floor).
    sampler: GroundSampler,
    /// The scene's cells, and with the interiors the doors lead to.
    cells: Vec<CellDoc>,
    builder_cells: Vec<CellDoc>,
    references: Vec<mir::Reference>,
    build_options: map_builder::BuildOptions,
    declutter: DeclutterChoice,
    interior: Option<InteriorScene>,
    footprints_on: bool,
    /// The storey or level split, for the report.
    split_lines: Vec<String>,
    entrance_elevation: Option<u8>,
    runs: Vec<Run>,
    critters: Vec<map_builder::CritterPlacement>,
    people_skipped: Vec<PersonSkip>,
    /// What the enable-group pass did (`enable_groups`).
    groups: map::GroupsReport,
    /// For a building spilled over several maps: the z band of its
    /// storeys, to give each map only its own people.
    critter_band: Option<[f32; 2]>,
    /// The map's readability dials (`Inputs::readability`), its turn of the
    /// world, the calibration it is projected with, and what its window
    /// leaves off (`map::Scene`'s).
    pub(crate) readability: crate::readability::Readability,
    pub(crate) yaw: mir::WorldYaw,
    pub(crate) calibration: foundry_render::Calibration,
    pub(crate) clip: crate::readability::Clip,
    /// The window's placement for the view border (`fit_view_border`).
    pub(crate) view_fit: Option<crate::view_fit::ViewFit>,
    /// Target B (`render_target = "backdrop"`): the map's effective
    /// `[backdrop]` settings; `None`: Target A.
    backdrop: Option<crate::target_b::Backdrop>,
    /// One district of a split source (`[[maps.districts]]`).
    district: Option<DistrictOf>,
    /// The map's `[routes]` settings when `coherent_routes` is on (the
    /// plan itself is `build_options.routes`).
    routes: Option<crate::target_b::Routes>,
    /// One map of a town-map hub (`hub = true`, contracts 12.6).
    hub: Option<hub::HubOf>,
    /// A hub pocket above another level: that level at this map's window
    /// and spacing, sliced and painted only as the composer's dimmed
    /// `lower` context; never built.
    context_run: Option<Box<Run>>,
    /// A hub plaza vignette's walkable hexes (`hub::choose_plaza`): the
    /// picture fades to dark away from them; `None` elsewhere.
    plaza: Option<std::sync::Arc<BTreeSet<i32>>>,
    /// One map of an interior of more than three storeys ([`further`]).
    share: Option<further::ShareOf>,
}

/// What makes a map of the plan one district of a split source.
#[derive(Debug, Clone)]
struct DistrictOf {
    /// The split's name (the source map's stem), this district's index and
    /// how many there are.
    split: std::sync::Arc<map_builder::districts::DistrictSplit>,
    index: usize,
    of: usize,
    /// The split's own lines (cuts, shares, windows), on the first
    /// district only.
    lines: Vec<String>,
}

/// The planned layer.
struct Plan {
    maps: Vec<MapRun>,
    stairs: Vec<map_builder::StairLink>,
    /// The town-map hubs (`hub = true`, either one for a standalone hub layer
    /// or one per hub area in a rendered whole-world layer).
    hubs: Vec<hub::HubState>,
    /// A whole-world layer (`world = ...`): its interiors take the world's
    /// storey rule ([`world_storeys`]).
    world: bool,
    /// Map stems already claimed in the layer (from `LayerSpec`, explicit
    /// districts, and any automatically split districts allocated so far).
    taken_stems: BTreeSet<String>,
    /// Remaining extra map slots before hitting the engine's `MAX_MAP` cap.
    extra_map_budget: usize,
    /// Interiors whose further storeys are planned after every other map.
    further: Vec<further::Queued>,
}

/// The open hexes of a run from its standable set.
fn open_of(
    policy: OpenPolicy,
    standable: &[i32],
    walkers: &BTreeSet<i32>,
    references: &[mir::Reference],
    frame: &map_builder::walk::Frame,
) -> (BTreeSet<i32>, OpenHexes) {
    let open: BTreeSet<i32> = match policy {
        OpenPolicy::Everywhere => standable.iter().copied().collect(),
        OpenPolicy::NearDoors => {
            let near: BTreeSet<i32> = references
                .iter()
                .filter(|r| r.teleport.is_some())
                .filter_map(|r| {
                    let [x, y, _] = r.transform.position;
                    frame.hex_of_source(f64::from(x), f64::from(y))
                })
                .flat_map(|door| map_builder::exits::hexes_around(door, map::DOOR_APPROACH, false))
                .collect();
            standable
                .iter()
                .copied()
                .filter(|h| near.contains(h))
                .collect()
        }
    };
    let counts = OpenHexes {
        policy,
        standable: standable.len(),
        opened: open.len(),
        walkers: walkers.len(),
    };
    (open, counts)
}

fn walkers_of(
    frame: &map_builder::walk::Frame,
    sampler: &GroundSampler,
    cells: &[CellDoc],
    options: &map_builder::BuildOptions,
) -> BTreeSet<i32> {
    let (verdicts, _) = map_builder::walk::verdicts(frame, sampler, cells, &[], options);
    verdicts
        .iter()
        .enumerate()
        .filter(|(_, v)| **v == map_builder::walk::Verdict::Walkable)
        .map(|(hex, _)| hex as i32)
        .collect()
}

fn empty_run(label: String, what: String, elevation: u8) -> Run {
    Run {
        label,
        what,
        elevation,
        references: Vec::new(),
        slicer_sampler: None,
        slicer_config: map_slicer::SlicerConfig::default(),
        terrain: Terrain::Land,
        interior: None,
        level: None,
        open: OpenHexes {
            policy: OpenPolicy::Everywhere,
            standable: 0,
            opened: 0,
            walkers: 0,
        },
        doors: None,
        arrival_corridor: Vec::new(),
        tile_weight: 0,
        decks: 0,
        estimate: None,
        budget: map_slicer::Budget {
            walls: 0,
            scenery: 0,
            items: 0,
        },
        tile_cap: 0,
        sliced: None,
        ground: None,
        squares: Vec::new(),
        art: Vec::new(),
        placements: Vec::new(),
        doors_demoted: 0,
        context: None,
        ground_image: None,
        painted: None,
        under_floor: None,
        fade_floor: None,
        thresholds: Vec::new(),
    }
}

/// The lower-level context of an elevation (`lower_level_dim` above 0;
/// `crate::readability`): the squares within `lower_level_reach` of its
/// walkable hexes (`walkers`), the picture of run `source` moved down by
/// `storeys` storeys.
fn context_plan(
    readability: &crate::readability::Readability,
    walkers: &BTreeSet<i32>,
    source: usize,
    storeys: f64,
    from: String,
) -> Option<ContextPlan> {
    if readability.lower_level_dim <= 0.0 {
        return None;
    }
    let mut mask = vec![false; 40_000];
    for &h in walkers {
        if let Some(m) = usize::try_from(h).ok().and_then(|h| mask.get_mut(h)) {
            *m = true;
        }
    }
    let squares = map_builder::context::reach_squares(&mask, readability.lower_level_reach);
    // About one tile for four squares of context, at most the dial's.
    let tiles = (readability.lower_level_tiles as usize).min(squares.len().div_ceil(4));
    Some(ContextPlan {
        source,
        shift: map_builder::context::shift_of(vec![storeys], 96.0),
        storeys,
        from,
        squares,
        tiles,
        painted: 0,
        pixels: 0,
    })
}

/// Kinds that are never a deck.
const NOT_DECKS: &[&str] = &[
    "NPC_", "CREA", "LVLN", "LVLC", "DOOR", "CONT", "WEAP", "ARMO", "AMMO", "ALCH", "MISC", "BOOK",
    "KEYM", "NOTE", "LIGH", "SOUN", "ACTI", "TERM", "FURN", "IDLM",
];

/// Smallest plan area (units²) of a deck: about two hexes.
const DECK_MIN_AREA: f64 = 8_000.0;

/// The references that carry `level`'s walking surface: for each of its
/// navmesh triangles, the reference with the smallest placed footprint
/// whose bounds hold the triangle's centroid (plan inside, height within
/// 40 units); a reference chosen by two or more triangles is a deck.
fn deck_references(
    mir: &Mir,
    cells: &[CellDoc],
    level: &map_builder::ExteriorLevel,
    references: &[mir::Reference],
) -> BTreeSet<String> {
    let mut centroids: Vec<[f32; 3]> = Vec::new();
    for cell in cells {
        for navmesh in &cell.navmeshes {
            let form = navmesh.form.to_string();
            for (i, t) in navmesh.triangles.iter().enumerate() {
                if !level.triangles.contains(&(form.clone(), i as u32)) {
                    continue;
                }
                let mut c = [0.0f32; 3];
                let mut ok = true;
                for v in t.vertices {
                    match navmesh.vertices.get(v as usize) {
                        Some(p) => {
                            for k in 0..3 {
                                c[k] += p[k] / 3.0;
                            }
                        }
                        None => ok = false,
                    }
                }
                if ok {
                    centroids.push(c);
                }
            }
        }
    }
    struct Candidate {
        key: String,
        polygon: Vec<[f64; 2]>,
        area: f64,
        z: [f32; 2],
    }
    let candidates: Vec<Candidate> = references
        .iter()
        .filter(|r| !r.flags.deleted && r.transform.is_finite())
        .filter(|r| {
            !r.base_kind
                .as_deref()
                .is_some_and(|k| NOT_DECKS.contains(&k))
        })
        .filter_map(|r| {
            let bounds = r
                .mesh
                .as_deref()
                .and_then(|hash| mir.manifest().mesh_info.get(hash))
                .and_then(|info| info.bounds)?;
            let footprint = map_slicer::Footprint::of(&r.transform, bounds);
            (footprint.area >= DECK_MIN_AREA).then(|| Candidate {
                key: r.form.to_string(),
                polygon: footprint.polygon,
                area: footprint.area,
                z: footprint.z,
            })
        })
        .collect();
    let inside = |polygon: &[[f64; 2]], p: [f64; 2]| {
        // Convex, counter-clockwise.
        let n = polygon.len();
        n >= 3
            && (0..n).all(|i| {
                let a = polygon[i];
                let b = polygon[(i + 1) % n];
                (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= -1e-6
            })
    };
    let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &centroids {
        let p = [f64::from(c[0]), f64::from(c[1])];
        let best = candidates
            .iter()
            .filter(|k| c[2] >= k.z[0] - 40.0 && c[2] <= k.z[1] + 40.0)
            .filter(|k| inside(&k.polygon, p))
            .min_by(|a, b| a.area.total_cmp(&b.area).then_with(|| a.key.cmp(&b.key)));
        if let Some(best) = best {
            *votes.entry(best.key.as_str()).or_default() += 1;
        }
    }
    votes
        .into_iter()
        .filter(|(_, n)| *n >= 2)
        .map(|(k, _)| k.to_owned())
        .collect()
}

/// The exterior entrance target of a levels build: the slice's `entrance`,
/// else the position of the window's first door leading to another
/// worldspace (the town gate); with its height when known.
fn exterior_entrance(
    slice: &SliceSpec,
    references: &[mir::Reference],
    yaw: &mir::WorldYaw,
) -> Option<([f32; 2], Option<f32>, String)> {
    if let Some(p) = slice.entrance {
        return Some((
            yaw.apply_xy(p[0], p[1]),
            None,
            "the slice's entrance".to_owned(),
        ));
    }
    let worldspace = slice.worldspace.to_ascii_lowercase();
    references
        .iter()
        .filter(|r| !r.flags.deleted && r.transform.is_finite())
        .filter(|r| {
            r.teleport
                .as_ref()
                .and_then(|t| t.cell.as_ref())
                .is_some_and(|c| match &c.location {
                    CellLocation::Exterior { worldspace: w, .. } => {
                        !w.eq_ignore_ascii_case(&worldspace)
                    }
                    CellLocation::Interior => false,
                })
        })
        .min_by(|a, b| a.form.cmp(&b.form))
        .map(|r| {
            let [x, y, z] = r.transform.position;
            (
                [x, y],
                Some(z),
                format!("door {}, the first leading out of the worldspace", r.form),
            )
        })
}

/// A district's planning inputs (contracts 12.3): its window, and the
/// whole source's level split, so that elevation `e` is the same surface
/// on every district.
struct DistrictInput<'a> {
    window: MapWindow,
    levels: Option<&'a map_builder::levels::LevelSplit>,
}

/// Whether an exterior `levels = "auto"` split produced a single level whose
/// entire navmesh stands more than `max_height` above the terrain (such as a
/// sky deck, monument observatory, rooftop worldspace, or elevated highway
/// with no ground-level navmesh below it). Without `BuildOptions::level`, the
/// single-level exterior walkability pass drops every triangle above
/// `navmesh_max_height`, turning the entire navmeshed cell into `OffNavmesh`.
fn is_elevated_single_level(split: &map_builder::levels::LevelSplit, max_height: f32) -> bool {
    split.level_count() == 1
        && !split.regions.is_empty()
        && split
            .regions
            .iter()
            .all(|r| r.above_terrain.is_some_and(|h| h > max_height))
}

/// Plans one exterior map: one run, or one per level with `levels = "auto"`.
fn plan_exterior(
    inputs: &Inputs,
    mir: &Mir,
    map_index: usize,
    stairs: &mut Vec<map_builder::StairLink>,
) -> Result<MapRun, ConvertError> {
    plan_exterior_with(inputs, mir, map_index, stairs, None, None).map(|(run, _)| run)
}

/// Whether an exterior map takes the focus fit (contracts 12.4, "Per-map
/// spacing"): its target is `backdrop` and nothing sets its
/// `units_per_hex`.
fn needs_focus_fit(inputs: &Inputs) -> Result<bool, ConvertError> {
    Ok(
        inputs.render_target()? == crate::target_b::RenderTarget::Backdrop
            && inputs
                .slice
                .readability
                .as_ref()
                .and_then(|r| r.units_per_hex)
                .is_none()
            && inputs.readability_cli.units_per_hex.is_none(),
    )
}

/// What the focus fit chose for one exterior.
struct FocusFit {
    /// The map's inputs at the chosen spacing.
    inputs: Inputs,
    /// The window, centred on the focus area.
    window: MapWindow,
    /// The focus area's centre (turned source space).
    centre: [f64; 2],
    lines: Vec<String>,
}

/// Source units of walkable margin kept around each focus point.
const FOCUS_MARGIN_UNITS: f64 = 5.0 * BACKDROP_INTERIOR_UNITS_PER_HEX;

/// The focus fit of one exterior under the backdrop profile (contracts
/// 12.4, "Per-map spacing"): the map is planned once at the spacing at
/// which its whole navmesh fits the camera box (at least 56, at most 280:
/// the probe); its focus area is the layer's destinations on it
/// (`route_lists` with the focus filter: teleport doors into the layer's
/// other maps, named people, terminals, quest objects) and the coherent
/// routes' centre lines between them, each point with
/// [`FOCUS_MARGIN_UNITS`] around it; the spacing is the smallest at or above
/// [`BACKDROP_INTERIOR_UNITS_PER_HEX`] at which that area fits the camera box
/// (`view_fit::fit`), capped at [`BACKDROP_MAX_UNITS_PER_HEX`]; the window
/// is centred on the area. The build then closes walkable ground outside
/// the camera box (`BuildOptions::view_box_only`).
fn focus_fit(inputs: &Inputs, mir: &Mir, maps: &[LayerMap]) -> Result<FocusFit, ConvertError> {
    let probe_inputs = focus_probe(inputs, mir)?;
    let mut stairs = Vec::new();
    let (probe, _) = plan_exterior_with(&probe_inputs, mir, 0, &mut stairs, None, None)?;
    focus_fit_from(
        inputs,
        mir,
        maps,
        &probe_inputs,
        &probe,
        &stairs,
        None,
        &[],
        false,
    )
}

/// `inputs` with `units_per_hex` set to `units`.
fn inputs_at(inputs: &Inputs, units: f64) -> Inputs {
    let mut slice = inputs.slice.clone();
    let mut spec = slice.readability.clone().unwrap_or_default();
    spec.units_per_hex = Some(units);
    slice.readability = Some(spec);
    Inputs {
        slice,
        ..inputs.clone()
    }
}

/// The focus fit's probe ([`focus_fit`]): `inputs` at the spacing at which
/// the whole navmesh fits the camera box (56 to 280).
fn focus_probe(inputs: &Inputs, mir: &Mir) -> Result<Inputs, ConvertError> {
    let at = |units: f64| inputs_at(inputs, units);
    // The probe: the whole navmesh in the camera box.
    let mut units = BACKDROP_INTERIOR_UNITS_PER_HEX;
    for _ in 0..3 {
        let probe = at(units);
        let readability = probe.readability()?;
        let calibration = readability.map_calibration(&probe.calibration);
        let projection = Projection::new(&calibration).map_err(stage)?;
        let yaw = readability.yaw(probe.slice.center(), &probe.calibration);
        let (_, fit) = map::placed_window(&probe, mir, &readability, &projection, &yaw)?;
        let needed = fit.map_or(units, |f| f.smallest_units_per_hex.ceil());
        let next = needed.clamp(BACKDROP_INTERIOR_UNITS_PER_HEX, 280.0);
        if next <= units {
            break;
        }
        units = next;
    }
    Ok(at(units))
}

/// The rest of [`focus_fit`] over a planned probe (`probe_inputs` and its
/// plan `probe`, with the stairs it made). With `level`, only the
/// destinations and route hexes on that elevation of the probe count (one
/// pocket of a town-map hub), and `extra` (turned source space) joins the
/// anchors (a pocket's portal, crossings and entrance target).
#[allow(clippy::too_many_arguments)]
fn focus_fit_from(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    probe_inputs: &Inputs,
    probe: &MapRun,
    stairs: &[map_builder::StairLink],
    level: Option<u8>,
    extra: &[[f64; 2]],
    extra_only: bool,
) -> Result<FocusFit, ConvertError> {
    let at = |units: f64| inputs_at(inputs, units);
    let units = probe_inputs
        .slice
        .readability
        .as_ref()
        .and_then(|r| r.units_per_hex)
        .unwrap_or(BACKDROP_INTERIOR_UNITS_PER_HEX);
    let frame = map_builder::walk::Frame::new(&probe.window, &probe.projection).map_err(stage)?;
    // The layer's other maps, by their cells' editor ids.
    let cells: BTreeSet<String> = maps
        .iter()
        .filter_map(|m| m.slice.interior.as_deref())
        .map(str::to_ascii_lowercase)
        .collect();
    let records = mir.records().map_err(stage)?;
    let referenced = crate::cache::referenced_refs(mir).unwrap_or_default();
    let (mut all_destinations, occupied, _) =
        route_lists(probe, &records, &referenced, &frame, Some(&cells));
    if let Some(level) = level {
        all_destinations.retain(|d| d.elevation == level);
    }
    // A hub plaza: its own points alone (its samples and targets).
    if extra_only {
        all_destinations.clear();
    }
    let source_of = |hex: i32| frame.hex_centre_tile(hex).map(|t| frame.source_of_tile(t));
    let mut points: Vec<[f64; 2]> = Vec::new();
    let push = |hex: i32, points: &mut Vec<[f64; 2]>| {
        if let Some(p) = source_of(hex) {
            points.push(p);
        }
    };
    // The anchors: the teleport doors into the layer's other maps (all the
    // destinations when there is none). The others join nearest the
    // anchors' centre first, each while the area still fits the camera box
    // at the readable maximum: a far camp's quest objects do not spread the
    // map the layer is about.
    let probe_border = {
        let calibration = probe_inputs
            .readability()?
            .map_calibration(&probe_inputs.calibration);
        let projection = Projection::new(&calibration).map_err(stage)?;
        let window = MapWindow::from_center(inputs.slice.center(), projection.tile_units());
        crate::view_fit::border_box(&window, &projection)
            .map(|b| [(b[1][0] - b[0][0]) / units, (b[1][1] - b[0][1]) / units])
            .unwrap_or([110.0, 110.0])
    };
    let needs = |pts: &[[f64; 2]]| {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in pts {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k] - FOCUS_MARGIN_UNITS);
                hi[k] = hi[k].max(p[k] + FOCUS_MARGIN_UNITS);
            }
        }
        ((hi[0] - lo[0]) / probe_border[0]).max((hi[1] - lo[1]) / probe_border[1])
    };
    let is_anchor = |d: &map_builder::routes::RouteDestination| {
        d.kind == map_builder::routes::DestinationKind::TeleportDoor
    };
    let mut destinations: Vec<map_builder::routes::RouteDestination> =
        if all_destinations.iter().any(is_anchor) {
            all_destinations
                .iter()
                .filter(|d| is_anchor(d))
                .cloned()
                .collect()
        } else {
            all_destinations.clone()
        };
    let mut anchor_points: Vec<[f64; 2]> = destinations
        .iter()
        .filter_map(|d| source_of(d.hex))
        .collect();
    if let Some([x, y]) = inputs.slice.entrance.filter(|_| !extra_only) {
        let [x, y] = probe.yaw.apply_xy(x, y);
        anchor_points.push([f64::from(x), f64::from(y)]);
    }
    anchor_points.extend_from_slice(extra);
    let centre = {
        let n = anchor_points.len().max(1) as f64;
        let sum = anchor_points
            .iter()
            .fold([0.0, 0.0], |a, p| [a[0] + p[0], a[1] + p[1]]);
        [sum[0] / n, sum[1] / n]
    };
    let mut rest: Vec<&map_builder::routes::RouteDestination> = all_destinations
        .iter()
        .filter(|d| !destinations.contains(d))
        .collect();
    rest.sort_by(|a, b| {
        let d = |x: &map_builder::routes::RouteDestination| {
            source_of(x.hex).map_or(f64::INFINITY, |p| {
                (p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2)
            })
        };
        d(a).total_cmp(&d(b))
            .then((a.elevation, a.hex).cmp(&(b.elevation, b.hex)))
    });
    let mut chosen = anchor_points.clone();
    let mut left_out = 0usize;
    for d in rest {
        let Some(p) = source_of(d.hex) else { continue };
        chosen.push(p);
        if needs(&chosen) <= BACKDROP_MAX_UNITS_PER_HEX {
            destinations.push(d.clone());
        } else {
            chosen.pop();
            left_out += 1;
        }
    }
    for p in &anchor_points {
        points.push(*p);
    }
    for d in &destinations {
        push(d.hex, &mut points);
    }
    let mut route_hexes = 0usize;
    if !destinations.is_empty() {
        let elevations = probe
            .runs
            .iter()
            .map(|r| usize::from(r.elevation) + 1)
            .max()
            .unwrap_or(1);
        let mut walkable = vec![vec![false; 40_000]; elevations];
        for run in &probe.runs {
            let hexes: Vec<i32> = match &run.slicer_config.landmark_walkers {
                Some(w) => w.iter().copied().collect(),
                None => run.slicer_config.open_hexes.iter().copied().collect(),
            };
            walkable[usize::from(run.elevation)] = map_builder::routes::mask(&hexes);
        }
        let entrances: Vec<(u8, i32)> = match probe
            .build_options
            .entrance_near
            .filter(|_| inputs.slice.entrance.is_some())
            .and_then(|[x, y]| frame.hex_of_source(f64::from(x), f64::from(y)))
        {
            Some(hex) => vec![(probe.entrance_elevation.unwrap_or(0), hex)],
            None => {
                let mut sorted = destinations.clone();
                sorted.sort_by_key(|d| (d.elevation, d.hex));
                vec![(sorted[0].elevation, sorted[0].hex)]
            }
        };
        let input = map_builder::routes::RouteInput {
            map: 0,
            frame: &frame,
            walkable: &walkable,
            stairs,
            entrances,
            destinations: destinations.clone(),
            occupied,
            options: map_builder::routes::RouteOptions::default(),
        };
        if let Ok(routes) = map_builder::routes::plan_routes(&input) {
            for e in &routes.elevations {
                if level.is_some_and(|l| l != e.elevation) {
                    continue;
                }
                for &h in &e.path {
                    push(h, &mut points);
                    route_hexes += 1;
                }
            }
        }
    }
    let readability = probe_inputs.readability()?;
    let yaw = readability.yaw(inputs.slice.center(), &inputs.calibration);
    let lines_head = format!(
        "focus fit: probe at {units} units per hex (the whole navmesh in the camera box); focus \
         area: {} destinations ({}; {left_out} more left out, beyond what fits the camera box \
         at the readable maximum) and {route_hexes} route hexes between them, {:.0} units \
         around each",
        destinations.len(),
        {
            let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
            for d in &destinations {
                *kinds.entry(format!("{:?}", d.kind)).or_default() += 1;
            }
            kinds
                .iter()
                .map(|(k, n)| format!("{n} {k}"))
                .collect::<Vec<_>>()
                .join(", ")
        },
        FOCUS_MARGIN_UNITS
    );
    if points.is_empty() {
        // Nothing to focus on: the probe's own fit.
        return Ok(FocusFit {
            window: probe.window,
            centre: [
                f64::from(probe.window.x_west + probe.window.size * 0.5),
                f64::from(probe.window.y_north - probe.window.size * 0.5),
            ],
            inputs: probe_inputs.clone(),
            lines: vec![
                lines_head,
                "focus fit: no destination on the map; the probe's spacing and window kept"
                    .to_owned(),
            ],
        });
    }
    let m = FOCUS_MARGIN_UNITS;
    let padded: Vec<[f64; 2]> = points
        .iter()
        .flat_map(|p| {
            [
                [p[0] - m, p[1] - m],
                [p[0] + m, p[1] - m],
                [p[0] - m, p[1] + m],
                [p[0] + m, p[1] + m],
            ]
        })
        .collect();
    let probe_calibration = readability.map_calibration(&probe_inputs.calibration);
    let probe_projection = Projection::new(&probe_calibration).map_err(stage)?;
    let window0 = MapWindow::from_center(inputs.slice.center(), probe_projection.tile_units());
    let smallest = crate::view_fit::fit(
        &window0,
        &probe_projection,
        &padded,
        yaw.centre(),
        readability.world_yaw_deg,
        units,
    )
    .map_or(BACKDROP_INTERIOR_UNITS_PER_HEX, |f| {
        f.smallest_units_per_hex
    });
    let chosen = smallest
        .ceil()
        .clamp(BACKDROP_INTERIOR_UNITS_PER_HEX, BACKDROP_MAX_UNITS_PER_HEX);
    let fitted = at(chosen);
    let r = fitted.readability()?;
    let calibration = r.map_calibration(&fitted.calibration);
    let projection = Projection::new(&calibration).map_err(stage)?;
    let window = MapWindow::from_center(inputs.slice.center(), projection.tile_units());
    let fit = crate::view_fit::fit(
        &window,
        &projection,
        &padded,
        yaw.centre(),
        r.world_yaw_deg,
        chosen,
    )
    .ok_or_else(|| stage("focus fit: no border box"))?;
    let window = MapWindow::from_center(fit.centre_after, projection.tile_units());
    let (lo, hi) = (fit.extent[0], fit.extent[1]);
    Ok(FocusFit {
        inputs: fitted,
        window,
        centre: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0],
        lines: vec![
            lines_head,
            format!(
                "focus fit: the area is {:.0} by {:.0} units; it fits the camera box from {:.1} \
                 units per hex; spacing {chosen} (at least {}, at most {}){}; window centred on \
                 it at ({:.0}, {:.0})",
                hi[0] - lo[0],
                hi[1] - lo[1],
                smallest,
                BACKDROP_INTERIOR_UNITS_PER_HEX,
                BACKDROP_MAX_UNITS_PER_HEX,
                if smallest > BACKDROP_MAX_UNITS_PER_HEX {
                    format!(
                        ", capped: {:.1} hexes of the area lie past the box on each side across and {:.1} along",
                        fit.overflow[0], fit.overflow[2]
                    )
                } else {
                    String::new()
                },
                fit.centre_after[0],
                fit.centre_after[1]
            ),
        ],
    })
}

/// The default entrance of a layer's start map (contracts 12.4, "Default
/// entrance"), when no `entrance` key gives one: the lowest elevation that
/// holds a focus destination (else the lowest), within it the largest
/// walkable component (inside the camera box), and in it the hex nearest
/// the focus area's centre; never a perch (a small separate component).
fn default_entrance(map: &mut MapRun, centre: &[f64; 2]) {
    let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) else {
        return;
    };
    let mut chosen: Option<(u8, i32, usize)> = None;
    let mut elevations: Vec<u8> = map.runs.iter().map(|r| r.elevation).collect();
    elevations.sort_unstable();
    let holds: BTreeSet<u8> = map
        .references
        .iter()
        .filter(|r| r.teleport.is_some() || matches!(r.base_kind.as_deref(), Some("NPC_" | "TERM")))
        .map(|r| reference_elevation(map, r))
        .collect();
    let lowest = elevations
        .iter()
        .copied()
        .find(|e| holds.contains(e))
        .or_else(|| elevations.first().copied());
    let Some(e) = lowest else { return };
    let Some(run) = map.runs.iter().find(|r| r.elevation == e) else {
        return;
    };
    let walkers: BTreeSet<i32> = match &run.slicer_config.landmark_walkers {
        Some(w) => w.iter().copied().collect(),
        None => run.slicer_config.open_hexes.iter().copied().collect(),
    };
    let inside: BTreeSet<i32> = walkers
        .into_iter()
        .filter(|h| map_builder::inside_view_border(*h))
        .collect();
    // The largest component.
    let mut seen: BTreeSet<i32> = BTreeSet::new();
    let mut best: Vec<i32> = Vec::new();
    for &start in &inside {
        if !seen.insert(start) {
            continue;
        }
        let mut component = vec![start];
        let mut at = 0;
        while at < component.len() {
            let h = component[at];
            at += 1;
            for n in map_builder::walk::neighbours(h) {
                if inside.contains(&n) && seen.insert(n) {
                    component.push(n);
                }
            }
        }
        if component.len() > best.len() {
            best = component;
        }
    }
    for &h in &best {
        let Some(tile) = frame.hex_centre_tile(h) else {
            continue;
        };
        let p = frame.source_of_tile(tile);
        let d = ((p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2)) as usize;
        if chosen.is_none_or(|(_, ch, cd)| (d, h) < (cd, ch)) {
            chosen = Some((e, h, d));
        }
    }
    let Some((e, hex, _)) = chosen else { return };
    let Some(tile) = frame.hex_centre_tile(hex) else {
        return;
    };
    let p = frame.source_of_tile(tile);
    map.build_options.entrance_near = Some([p[0] as f32, p[1] as f32]);
    // The largest component as the build finds it (painted walls and
    // closed pockets change the walk pass's), nearest that point.
    map.build_options.entrance_in_main = true;
    map.entrance_elevation = Some(e);
    map.split_lines.push(format!(
        "default entrance: elevation {e} (the lowest holding a destination), hex {hex} of its \
         largest walkable component ({} hexes), nearest the focus centre ({:.0}, {:.0})",
        best.len(),
        centre[0],
        centre[1]
    ));
}

/// [`plan_exterior`], for a district of a split source when `district` is
/// given (its stairs are not made: the whole source's are moved to the
/// districts, `map_builder::districts::assign_stairs`); returns the level
/// split it used.
fn plan_exterior_with(
    inputs: &Inputs,
    mir: &Mir,
    map_index: usize,
    stairs: &mut Vec<map_builder::StairLink>,
    district: Option<&DistrictInput>,
    window: Option<MapWindow>,
) -> Result<(MapRun, Option<map_builder::levels::LevelSplit>), ConvertError> {
    let mut scene = map::scene_in(inputs, mir, district.map(|d| d.window).or(window))?;
    if clear_exterior_clip(district.is_some(), inputs.slice.world_exit) {
        // A district's window is fitted to its own ground, and a whole-world
        // exterior's window may be fitted narrower into a gap between windows:
        // a door of another window outside it is that window's to place.
        scene.clip.references.clear();
    }
    let declutter = map::apply_declutter(inputs, mir, &mut scene)?;
    // A whole-world layer's exterior (its slice has `world_exit`): every
    // usable reference is an object (`world_objects`).
    let world_usable = if inputs.slice.world_exit == Some(true) {
        world_objects(mir, &mut scene)?
    } else {
        0
    };
    let footprints_on = inputs.slice.footprints == Some(true);
    if footprints_on {
        scene.slicer_config.furniture = Some(map_slicer::FurnitureRule::default());
    }
    map::apply_slice_keys(&inputs.slice, &mut scene);
    if inputs.slice.world_exit == Some(true) {
        let records = mir.records().map_err(stage)?;
        scene.build_options.world_exit_barred = records
            .worldspace_bars_fast_travel(&inputs.slice.worldspace)
            .map_err(stage)?;
    }
    map::apply_enable_groups(inputs, mir, &mut scene, false)?;
    let frame = map_builder::walk::Frame::new(&scene.window, &scene.projection).map_err(stage)?;
    let mut runs = Vec::new();
    let mut split_lines = Vec::new();
    if world_usable > 0 {
        split_lines.push(format!(
            "usable references (a whole-world layer): {world_usable} objects whatever the declutter table says"
        ));
    }
    let mut entrance_elevation = None;
    let stem = inputs.slice.map_stem();
    let levels = inputs.slice.levels.as_deref() == Some("auto");
    let split = levels.then(|| match district.and_then(|d| d.levels) {
        Some(whole) => whole.clone(),
        None => map_builder::levels::split_levels(
            &scene.cells,
            &frame,
            &scene.sampler,
            &map_builder::levels::LevelOptions::default(),
        ),
    });
    if let Some(split) = split.as_ref().filter(|s| {
        s.level_count() > 1 || is_elevated_single_level(s, scene.build_options.navmesh_max_height)
    }) {
        split_lines = split.summary();
        if split.level_count() == 1 {
            split_lines.push(
                "one elevated level above navmesh_max_height: built with level 0 navmesh"
                    .to_owned(),
            );
        }
        // The gate a turned or spread-out window leaves off is still the
        // entrance the slice means: refused below (`check_clips`).
        let mut candidates = scene.references.clone();
        candidates.extend(scene.clip.doors().cloned());
        let entrance = exterior_entrance(&inputs.slice, &candidates, &scene.yaw);
        if let Some((_, _, from)) = &entrance
            && let Some(door) = scene
                .clip
                .doors()
                .find(|d| from.contains(&d.form.to_string()))
        {
            return Err(stage(format!(
                "{}: the entrance, door {} (the first leading out of the worldspace), falls \
                 outside the map: the readability dials leave a window {} units square (today's \
                 {}); raise units_per_hex, move map_center or set entrance",
                inputs.slice.map_stem(),
                door.form,
                scene.clip.map_side,
                scene.clip.today_side
            )));
        }
        if let Some((point, z, from)) = &entrance {
            scene.build_options.entrance_near = Some(*point);
            let level = match z {
                Some(z) => split.level_of_point([point[0], point[1], *z]),
                None => (0..split.level_count())
                    .find(|k| split.surface_height(*k, point[0], point[1]).is_some()),
            };
            entrance_elevation = Some(level.unwrap_or(0));
            split_lines.push(format!(
                "entrance sought near ({:.0}, {:.0}), from {from}, on level {}",
                point[0],
                point[1],
                level.unwrap_or(0)
            ));
        }
        let policy = OpenPolicy::of(inputs.standalone);
        let clearance = map_builder::levels::LevelOptions::default().clearance;
        let plain_kinds: BTreeSet<&str> = scene
            .slicer_config
            .item_kinds
            .iter()
            .chain(scene.slicer_config.door_kinds.iter())
            .chain(scene.slicer_config.container_kinds.iter())
            .map(String::as_str)
            .collect();
        let usable = usable_furnishings(mir, &scene.references)?;
        let is_gameplay_ref = |r: &mir::Reference, key: &str| {
            is_level_gameplay_ref(
                r,
                key,
                &plain_kinds,
                &scene.slicer_config.object_references,
                &scene.slicer_config.holder_references,
                &usable,
            )
        };
        let is_world = inputs.slice.world_exit == Some(true);
        let standable_by_level: Vec<Vec<i32>> = (0..split.level_count())
            .map(|k| {
                let level = split.exterior_level(k);
                let options = map_builder::BuildOptions {
                    level: Some(level),
                    ..scene.build_options.clone()
                };
                map_builder::walk::standable_hexes(&frame, &scene.sampler, &scene.cells, &options)
            })
            .collect();
        let used_points_by_level: Vec<Vec<[f32; 2]>> = if is_world {
            let mut per = vec![Vec::new(); usize::from(split.level_count())];
            for r in &scene.references {
                let key = r.form.to_string();
                if r.teleport.is_some() || is_gameplay_ref(r, &key) {
                    let pos = r.transform.position;
                    let level = split
                        .level_of_point(pos)
                        .or_else(|| split.over(pos))
                        .unwrap_or(0);
                    if let Some(slot) = per.get_mut(usize::from(level)) {
                        slot.push([pos[0], pos[1]]);
                    }
                }
            }
            per
        } else {
            Vec::new()
        };
        let surviving_links = split.surviving_links(
            &frame,
            &standable_by_level,
            scene.build_options.door_reach.max(2),
            is_world,
            if is_world {
                scene.build_options.passage_max_length
            } else {
                0
            },
            &used_points_by_level,
        );
        let connected_levels: BTreeSet<u8> = {
            let start = entrance_elevation.unwrap_or(0);
            let mut visited = BTreeSet::from([start]);
            let mut queue = vec![start];
            while let Some(cur) = queue.pop() {
                for link in &surviving_links {
                    let [a, b] = link.levels;
                    if a == cur && visited.insert(b) {
                        queue.push(b);
                    } else if b == cur && visited.insert(a) {
                        queue.push(a);
                    }
                }
            }
            visited
        };
        let markers =
            MarkerLevels::of(&scene.cells, &connected_levels, |p| split.level_of_point(p));
        let GameplayLevels {
            levels: gameplay_level,
            lines: level_moves,
            off_ground: suppressed_e0,
        } = assign_gameplay_levels(
            split,
            &scene.references,
            is_gameplay_ref,
            |r| markers.near(&r.form),
            &connected_levels,
            clearance,
        );
        split_lines.extend(level_moves);
        if suppressed_e0 > 0 {
            split_lines.push(format!(
                "level 0 gameplay cleanup: removed {suppressed_e0} upper-level gameplay \
                 references (0 placements or blocking hexes left on level 0)"
            ));
        }
        for k in 0..split.level_count() {
            let level = split.exterior_level(k);
            let options = map_builder::BuildOptions {
                level: Some(level.clone()),
                ..scene.build_options.clone()
            };
            let standable = &standable_by_level[usize::from(k)];
            let walkers = walkers_of(&frame, &scene.sampler, &scene.cells, &options);
            let walkers_k = walkers.clone();
            let decks = if k == 0 {
                BTreeSet::new()
            } else {
                deck_references(mir, &scene.cells, &level, &scene.references)
            };
            // Level 0 draws static town architecture (the decks above stand
            // over the crater floor as they did on one level), while each
            // gameplay reference belongs to exactly one level so upper-level
            // gameplay objects never duplicate or leave blockers on level 0.
            // A level above draws its own references, anchored on themselves,
            // and its decks baked flat as its floor.
            let references: Vec<mir::Reference> = if k == 0 {
                scene
                    .references
                    .iter()
                    .filter(|r| {
                        let key = r.form.to_string();
                        gameplay_level.get(&key).copied().unwrap_or(0) == 0
                    })
                    .cloned()
                    .collect()
            } else {
                scene
                    .references
                    .iter()
                    .filter(|r| {
                        let key = r.form.to_string();
                        if decks.contains(&key) {
                            return true;
                        }
                        if let Some(&target) = gameplay_level.get(&key) {
                            return target == k;
                        }
                        let [x, y, z] = r.transform.position;
                        split.reference_level([x, y, z]) == Some(k)
                    })
                    .cloned()
                    .collect()
            };
            let doors: BTreeSet<String> = scene
                .references
                .iter()
                .filter(|r| {
                    r.teleport.is_some()
                        && gameplay_level
                            .get(&r.form.to_string())
                            .copied()
                            .unwrap_or(0)
                            == k
                })
                .map(|r| r.form.to_string())
                .collect();
            let (open, counts) = open_of(policy, standable, &walkers, &references, &frame);
            let mut config = map_slicer::SlicerConfig {
                open_hexes: open,
                landmark_walkers: Some(walkers),
                flat_references: decks.clone(),
                ..scene.slicer_config.clone()
            };
            // Each gameplay object and script holder belongs to one level only
            // (never duplicated or leaving blocking footprints on level 0); a
            // pinned object that is not a gameplay reference (a decorative
            // activator) stays pinned wherever it is drawn, as before.
            if !config.object_references.is_empty() {
                config
                    .object_references
                    .retain(|o| gameplay_level.get(o).is_none_or(|&t| t == k));
            }
            if !config.holder_references.is_empty() {
                config
                    .holder_references
                    .retain(|h| gameplay_level.get(h).copied().unwrap_or(0) == k);
            }
            let summary = split.levels.iter().find(|l| l.level == k);
            let mean_z = summary.map_or(0.0, |s| (s.z_range[0] + s.z_range[1]) * 0.5);
            let mut run = empty_run(
                format!("{stem} elevation {k}"),
                format!(
                    "level {k}: {} navmesh hexes, z {:.0} to {:.0}, {} references, {} decks baked flat",
                    summary.map_or(0, |s| s.hexes),
                    summary.map_or(0.0, |s| s.z_range[0]),
                    summary.map_or(0.0, |s| s.z_range[1]),
                    references.len(),
                    decks.len()
                ),
                k,
            );
            run.tile_weight = if k == 0 {
                10_000
            } else {
                (counts.standable / 2).max(16)
            };
            run.references = references;
            run.slicer_sampler = (k > 0).then(GroundSampler::default);
            run.slicer_config = config;
            run.terrain = if k == 0 {
                Terrain::Land
            } else {
                Terrain::Blank(mean_z)
            };
            if k > 0 {
                // The deck height above the town's ground under it: the
                // median over the level's walkable hexes.
                let storey = f64::from(scene.projection.storey_units());
                let mut heights: Vec<f64> = Vec::new();
                for &h in &walkers_k {
                    let Some(tile) = frame.hex_centre_tile(h) else {
                        continue;
                    };
                    let [x, y] = frame.source_of_tile(tile);
                    let (x, y) = (x as f32, y as f32);
                    if let (Some(top), Some(ground)) =
                        (split.surface_height(k, x, y), scene.sampler.height(x, y))
                    {
                        heights.push(f64::from(top - ground) / storey);
                    }
                }
                heights.sort_by(f64::total_cmp);
                let storeys = heights.get(heights.len() / 2).copied().unwrap_or(0.0);
                run.context = context_plan(
                    &scene.readability,
                    &walkers_k,
                    0,
                    storeys,
                    format!(
                        "the median height of the level's {} walkable hexes above the ground under them",
                        heights.len()
                    ),
                );
            }
            run.level = Some(level);
            run.open = counts;
            run.doors = Some(doors);
            run.decks = decks.len();
            runs.push(run);
        }
        if district.is_none() {
            stairs.extend(split.stair_links(map_index));
        }
    } else {
        if let Some(split) = &split {
            split_lines = split.summary();
            split_lines.push("one level: built as before".to_owned());
        }
        let mut run = empty_run(
            format!("{stem} elevation 0"),
            "the exterior window".to_owned(),
            0,
        );
        run.tile_weight = 10_000;
        run.references = scene.references.clone();
        run.slicer_config = scene.slicer_config.clone();
        run.open = scene.open;
        runs.push(run);
    }
    // Interiors the window's doors open on, for return positions.
    let mut builder_cells = scene.cells.clone();
    let mut seen = BTreeSet::new();
    for r in &scene.references {
        if let Some(cell) = r.teleport.as_ref().and_then(|t| t.cell.as_ref())
            && matches!(cell.location, CellLocation::Interior)
            && seen.insert(cell.form.to_string())
            && let Some(doc) = mir.interior_by_form(&cell.form).map_err(stage)?
        {
            builder_cells.push(doc);
        }
    }
    let mut options = scene.build_options.clone();
    options.level = None;
    Ok((
        MapRun {
            inputs: inputs.clone(),
            stem,
            window: scene.window,
            projection: scene.projection,
            worldspace: scene.worldspace,
            sampler: scene.sampler,
            cells: scene.cells,
            builder_cells,
            references: scene.references,
            build_options: options,
            declutter,
            interior: None,
            footprints_on,
            split_lines,
            entrance_elevation,
            runs,
            critters: Vec::new(),
            people_skipped: Vec::new(),
            groups: scene.groups,
            critter_band: None,
            readability: scene.readability,
            yaw: scene.yaw,
            calibration: scene.calibration,
            clip: scene.clip,
            view_fit: scene.view_fit,
            backdrop: None,
            district: None,
            routes: None,
            hub: None,
            context_run: None,
            plaza: None,
            share: None,
        },
        split,
    ))
}

/// Plans one interior: one run per storey with `storeys = "auto"` (the
/// three largest, or `storey_floors`), else today's one storey.
/// Largest `units_per_hex` a single-map interior view-box fit takes before
/// splitting the cell into linked district sub-maps (contracts 12.3, F1.3).
pub const MAX_VIEW_BOX_UNITS_PER_HEX: f64 = 127.0;

/// Minimum placed actors on one navmesh floor before crowding lowers the
/// single-map `units_per_hex` ceiling (F1.1).
pub const MIN_CROWD_ACTORS: usize = 4;

/// Minimum raw navmesh hexes per placed actor on a crowded interior floor
/// before the cell splits into districts at a finer scale (F1.1). In furnished
/// rooms where walls, counters and booths block 55–70% of floor hexes, 12 raw
/// navmesh hexes per actor preserves ~4–5 open walkable hexes per person.
pub const MIN_NAVMESH_HEXES_PER_ACTOR: f64 = 12.0;

/// Crowding-derived scale cap for an interior view-box fit.
#[derive(Debug, Clone, Copy)]
struct AutoDistrictCap {
    /// Effective maximum `units_per_hex` allowed on a single map (`<= 127`).
    max_units: f64,
    /// When crowding tightened the cap below [`MAX_VIEW_BOX_UNITS_PER_HEX`]:
    /// `(actors_on_floor, floor_area, floor_z)` of the tightest crowded floor.
    crowd: Option<(usize, f32, f32)>,
}

/// Computes the tightest crowding-derived `units_per_hex` ceiling across
/// `active_floors` of a split interior cell. Each non-deleted placed actor
/// (`NPC_` or `CREA`, hidden/grouped included) is assigned to its nearest
/// active navmesh floor within `[-DOOR_BELOW..=DOOR_ABOVE]` in height and
/// `250` source units in XY. Any floor with at least [`MIN_CROWD_ACTORS`]
/// actors caps single-map `units_per_hex` at
/// `floor(sqrt(area / (MIN_NAVMESH_HEXES_PER_ACTOR * actors))).max(min_units)`.
fn crowded_floor_max_units(
    split: &map_builder::storeys::StoreySplit,
    active_floors: &BTreeSet<usize>,
    references: &[mir::Reference],
    min_units: f64,
) -> Option<(f64, usize, f32, f32)> {
    const ACTOR_PLAN_REACH: f32 = 250.0;
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for r in references {
        if r.flags.deleted
            || !r.transform.is_finite()
            || !matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"))
        {
            continue;
        }
        let [x, y, z] = r.transform.position;
        let best = active_floors
            .iter()
            .filter_map(|&f| {
                let floor = split.floors.get(f)?;
                let dz = z - floor.floor_z;
                if !(-DOOR_BELOW..=DOOR_ABOVE).contains(&dz) {
                    return None;
                }
                let dx = (floor.min[0] - x).max(x - floor.max[0]).max(0.0);
                let dy = (floor.min[1] - y).max(y - floor.max[1]).max(0.0);
                let plan = dx.hypot(dy);
                (plan <= ACTOR_PLAN_REACH).then_some((f, plan, dz.abs()))
            })
            .min_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then_with(|| a.2.total_cmp(&b.2))
                    .then_with(|| a.0.cmp(&b.0))
            });
        if let Some((f, ..)) = best {
            *counts.entry(f).or_default() += 1;
        }
    }
    let mut tightest: Option<(f64, usize, f32, f32)> = None;
    for (f, count) in counts {
        if count < MIN_CROWD_ACTORS {
            continue;
        }
        let floor = &split.floors[f];
        if floor.area <= 0.0 {
            continue;
        }
        let cap = (f64::from(floor.area) / (MIN_NAVMESH_HEXES_PER_ACTOR * count as f64))
            .sqrt()
            .floor()
            .max(min_units);
        if cap < MAX_VIEW_BOX_UNITS_PER_HEX && tightest.is_none_or(|(best_cap, ..)| cap < best_cap)
        {
            tightest = Some((cap, count, floor.area, floor.floor_z));
        }
    }
    tightest
}

/// Fixed whole-cell storey layout of an interior cell, reused across every
/// district of a split so elevation `e` is the same storey everywhere.
struct InteriorLayout {
    split: Option<map_builder::storeys::StoreySplit>,
    storeys: Vec<Storey>,
    world_rule: Option<WorldStoreys>,
    chosen: Vec<usize>,
    all_references: Vec<mir::Reference>,
    /// The storeys it leaves out, on maps of their own ([`further`]).
    further: Option<std::sync::Arc<further::FurtherStoreys>>,
}

/// How one district of a split interior picks its storey layout.
enum InteriorDistrictLayout<'a> {
    /// Fixed whole-cell storey layout reused across seam- or stair-linked
    /// districts so elevation `e` is the same surface everywhere.
    Shared(&'a InteriorLayout),
    /// Independent per-wing storey layout for a void-separated split (zero
    /// walkable contact and zero cross-district stairs): computes storeys and
    /// stairs solely from navmesh triangles and teleport doors owned by this
    /// district, so no wing loses an elevation slot to another wing's storeys.
    Wing {
        split: &'a map_builder::districts::DistrictSplit,
        index: usize,
        all_references: &'a [mir::Reference],
    },
    /// Further map `number` (from 1) of an interior of more than three
    /// storeys ([`further`]).
    Further {
        layout: &'a InteriorLayout,
        further: &'a std::sync::Arc<further::FurtherStoreys>,
        number: usize,
    },
}

/// Inputs handed to one district of a split interior.
struct InteriorDistrictInput<'a> {
    window: MapWindow,
    layout: InteriorDistrictLayout<'a>,
}

/// Clones `cells` while degenerating navmesh triangles outside district
/// `index` of `split` to zero-area `[0, 0, 0]`, preserving every retained
/// triangle's original `(navmesh, index)` for [`map_builder::storeys::split_storeys`].
fn wing_cells_for(
    cells: &[CellDoc],
    split: &map_builder::districts::DistrictSplit,
    index: usize,
) -> Vec<CellDoc> {
    let mut out = cells.to_vec();
    for cell in &mut out {
        for nm in &mut cell.navmeshes {
            let verts = &nm.vertices;
            for tri in &mut nm.triangles {
                let keep = (|| {
                    let a = *verts.get(tri.vertices[0] as usize)?;
                    let b = *verts.get(tri.vertices[1] as usize)?;
                    let c = *verts.get(tri.vertices[2] as usize)?;
                    let cx = f64::from(a[0] + b[0] + c[0]) / 3.0;
                    let cy = f64::from(a[1] + b[1] + c[1]) / 3.0;
                    Some(split.owner_of([cx, cy]) == Some(index))
                })()
                .unwrap_or(false);
                if !keep {
                    tri.vertices = [0, 0, 0];
                }
            }
        }
    }
    out
}

/// Context passed into [`plan_interior_inner`]: either the live mutable
/// [`Plan`] (sequential path) or a read-only pre-plan snapshot (parallel path).
enum InteriorPlanCtx<'a> {
    Live(&'a mut Plan),
    Preplan { world: bool },
}

impl InteriorPlanCtx<'_> {
    fn world(&self) -> bool {
        match self {
            Self::Live(plan) => plan.world,
            Self::Preplan { world } => *world,
        }
    }

    fn extra_map_budget(&self) -> usize {
        match self {
            Self::Live(plan) => plan.extra_map_budget,
            Self::Preplan { .. } => usize::MAX,
        }
    }

    fn reborrow(&mut self) -> InteriorPlanCtx<'_> {
        match self {
            Self::Live(plan) => InteriorPlanCtx::Live(plan),
            Self::Preplan { world } => InteriorPlanCtx::Preplan { world: *world },
        }
    }
}

/// Result of [`plan_interior_inner`].
enum InteriorPlanOutcome {
    Run(Box<MapRun>, Box<InteriorLayout>),
    /// Auto-split already populated `plan.maps` and `plan.stairs` on the live
    /// sequential path.
    AutoSplit,
    /// Pre-planning hit an auto-district split that needs live `taken_stems` /
    /// `extra_map_budget` in sequence.
    NeedsSequential,
}

fn plan_interior(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let mut local_stairs = Vec::new();
    let InteriorPlanOutcome::Run(run, layout) = plan_interior_inner(
        inputs,
        mir,
        first_map,
        &mut local_stairs,
        InteriorPlanCtx::Live(plan),
        true,
        None,
    )?
    else {
        // Auto-split already populated `plan.maps` and `plan.stairs`.
        return Ok(());
    };
    let run = *run;
    queue_further(plan, inputs, *layout, vec![run.stem.clone()], None);
    plan.maps.push(run);
    plan.stairs.extend(local_stairs);
    Ok(())
}

/// Queues an interior's further maps ([`further`]), if it has any, and keeps
/// their numbers free.
fn queue_further(
    plan: &mut Plan,
    inputs: &Inputs,
    layout: InteriorLayout,
    first: Vec<String>,
    districts: Option<std::sync::Arc<map_builder::districts::DistrictSplit>>,
) {
    let Some(further) = layout.further.clone() else {
        return;
    };
    plan.extra_map_budget = plan.extra_map_budget.saturating_sub(further.maps.len());
    plan.further.push(further::Queued {
        inputs: inputs.clone(),
        layout: std::sync::Arc::new(layout),
        further,
        first,
        districts,
    });
}

fn plan_interior_with(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    stairs: &mut Vec<map_builder::StairLink>,
    plan: &mut Plan,
    district: Option<&InteriorDistrictInput<'_>>,
) -> Result<(MapRun, InteriorLayout), ConvertError> {
    match plan_interior_inner(
        inputs,
        mir,
        first_map,
        stairs,
        InteriorPlanCtx::Live(plan),
        false,
        district,
    )? {
        InteriorPlanOutcome::Run(run, layout) => Ok((*run, *layout)),
        InteriorPlanOutcome::AutoSplit | InteriorPlanOutcome::NeedsSequential => Err(stage(
            "plan_interior_with with allow_refit=false must return a run",
        )),
    }
}

fn plan_interior_inner(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    stairs: &mut Vec<map_builder::StairLink>,
    mut ctx: InteriorPlanCtx<'_>,
    allow_refit: bool,
    district: Option<&InteriorDistrictInput<'_>>,
) -> Result<InteriorPlanOutcome, ConvertError> {
    let world = ctx.world();
    let slice = &inputs.slice;
    let id = slice.interior.clone().unwrap_or_default();
    let scene_time = crate::timings::span("interior scene");
    let mut scene = map::interior_scene_in(inputs, mir, &id, district.map(|d| d.window))?;
    drop(scene_time);
    if district.is_some() {
        // A district's window is fitted to its own ground: a teleport door
        // outside it belongs to its owning sibling district.
        scene.clip.references.clear();
    }
    let declutter_time = crate::timings::span("declutter");
    let declutter = map::apply_declutter(inputs, mir, &mut scene)?;
    drop(declutter_time);
    let world_usable = if world {
        world_objects(mir, &mut scene)?
    } else {
        0
    };
    let footprints_on = slice.footprints == Some(true);
    if footprints_on {
        scene.slicer_config.furniture = Some(map_slicer::FurnitureRule::default());
    }
    map::apply_slice_keys(slice, &mut scene);
    let switched_off = map::apply_enable_groups(inputs, mir, &mut scene, world)?;
    let stem = slice.map_stem();
    let frame = map_builder::walk::Frame::new(&scene.window, &scene.projection).map_err(stage)?;
    let base_build = scene
        .build_options
        .interior
        .clone()
        .expect("an interior scene builds an interior");
    let mut options = scene.build_options.clone();
    options.interior = None;
    let room_floor = scene.interior.as_ref().map_or(0.0, |i| i.floor_z);
    let all_references: Vec<mir::Reference> = match district {
        Some(InteriorDistrictInput {
            layout:
                InteriorDistrictLayout::Shared(l) | InteriorDistrictLayout::Further { layout: l, .. },
            ..
        }) => l.all_references.clone(),
        Some(InteriorDistrictInput {
            layout: InteriorDistrictLayout::Wing { all_references, .. },
            ..
        }) => all_references.to_vec(),
        None => scene
            .cells
            .iter()
            .flat_map(|c| c.references.iter().cloned())
            .collect(),
    };
    let auto = slice.storeys.as_deref() == Some("auto");
    let split_options = map_builder::storeys::SplitOptions {
        below: base_build.below,
        above: base_build.above,
        floor_edge_connectors: world,
        ..map_builder::storeys::SplitOptions::default()
    };
    // One further map of an interior of more than three storeys.
    let own_further = match district {
        Some(InteriorDistrictInput {
            layout:
                InteriorDistrictLayout::Further {
                    layout,
                    further,
                    number,
                },
            ..
        }) => Some((*layout, &further.maps[number - 1])),
        _ => None,
    };
    let (split, storeys, world_rule, chosen) = if let Some(InteriorDistrictInput {
        layout: InteriorDistrictLayout::Shared(l),
        ..
    }) = district
    {
        (
            l.split.clone(),
            l.storeys.clone(),
            l.world_rule.clone(),
            l.chosen.clone(),
        )
    } else if let Some((l, map)) = own_further {
        (
            l.split.clone(),
            map.storeys.clone(),
            Some(map.rule.clone()),
            map.rule.chosen.clone(),
        )
    } else {
        let wing = match district {
            Some(InteriorDistrictInput {
                layout: InteriorDistrictLayout::Wing { split, index, .. },
                ..
            }) => Some((*split, *index)),
            _ => None,
        };
        let split = auto.then(|| {
            if let Some((d_split, k)) = wing {
                let filtered = wing_cells_for(&scene.cells, d_split, k);
                map_builder::storeys::split_storeys(&filtered, &split_options)
            } else {
                map_builder::storeys::split_storeys(&scene.cells, &split_options)
            }
        });
        // Storeys: the split's floors grouped by height (a floor whose height
        // lies in a larger floor's band is that storey's: a raised dais, an
        // area behind a counter the navmesh leaves unjoined), lowest first.
        let mut storeys: Vec<Storey> = split
            .as_ref()
            .map(|split| group_floors(split, &split_options))
            .unwrap_or_default();
        // A whole-world layer: landings join the storey they lead to, and the
        // storeys holding doors are kept first (`world_storeys`).
        let world_rule = match (&split, world && slice.storey_floors.is_none()) {
            (Some(split), true) => {
                let door_source = if wing.is_some() {
                    &all_references
                } else {
                    &scene.references
                };
                let doors: Vec<(String, [f32; 3])> = door_source
                    .iter()
                    .filter(|r| {
                        r.teleport.is_some()
                            && !r.flags.deleted
                            && r.transform.is_finite()
                            && wing.is_none_or(|(d_split, k)| {
                                d_split.owner_of([
                                    f64::from(r.transform.position[0]),
                                    f64::from(r.transform.position[1]),
                                ]) == Some(k)
                            })
                    })
                    .map(|r| (r.form.to_string(), r.transform.position))
                    .collect();
                Some(world_storeys(
                    split,
                    &mut storeys,
                    &doors,
                    scene.window.size,
                ))
            }
            _ => None,
        };
        let chosen: Vec<usize> = match &slice.storey_floors {
            Some(chosen) => {
                if let Some(bad) = chosen.iter().find(|f| **f >= storeys.len()) {
                    return Err(ConvertError::Slice {
                        name: slice.name.clone(),
                        reason: format!(
                            "storey_floors names storey {bad}; the cell has {} (0 to {})",
                            storeys.len(),
                            storeys.len().saturating_sub(1)
                        ),
                    });
                }
                chosen.clone()
            }
            None if world_rule.is_some() => world_rule
                .as_ref()
                .map_or_else(Vec::new, |w| w.chosen.clone()),
            None => {
                // At most three: the largest, in height order.
                let mut by_area: Vec<usize> = (0..storeys.len()).collect();
                by_area
                    .sort_by(|a, b| storeys[*b].area.total_cmp(&storeys[*a].area).then(a.cmp(b)));
                let mut keep: Vec<usize> = by_area.into_iter().take(3).collect();
                keep.sort_unstable();
                keep
            }
        };
        (split, storeys, world_rule, chosen)
    };
    // Whole-world interior view-box fit and F1.3 district split:
    // triggers when no explicit storey_floors, map_center, units_per_hex, or
    // districts were set, and either (a) storey selection merged at least one
    // XY-disjoint island whose navmesh exceeds the 110x110 view border, or
    // (b) a teleport door of the interior falls outside the view border.
    // Up to MAX_VIEW_BOX_UNITS_PER_HEX (127), the cell refits onto one map;
    // above 127, it splits into linked district sub-maps (contracts 12.3).
    if allow_refit
        && world
        && district.is_none()
        && slice.storey_floors.is_none()
        && slice.map_center.is_none()
        && slice.districts.is_none()
        && slice
            .readability
            .as_ref()
            .and_then(|r| r.units_per_hex)
            .is_none()
        && inputs.readability_cli.units_per_hex.is_none()
    {
        let has_merged = world_rule.as_ref().is_some_and(|r| !r.merged.is_empty());
        // Identify storeys relevant to the view-box fit: every chosen storey
        // that overlaps the initial window OR connects via navmesh connectors
        // to the primary storey (excluding off-window unlinked holding boxes
        // parked tens of thousands of units away in empty void).
        let mut active_storeys: BTreeSet<usize> = BTreeSet::new();
        let mut active_boxes: Vec<([f32; 2], [f32; 2])> = Vec::new();
        if let Some(split) = &split {
            let floor_in_window = |f_idx: usize| -> bool {
                let f = &split.floors[f_idx];
                let w = &scene.window;
                f.max[0] >= w.x_west
                    && f.min[0] <= w.x_west + w.size
                    && f.max[1] >= w.y_north - w.size
                    && f.min[1] <= w.y_north
            };
            let mut adj: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
            for c in &split.connectors {
                let ss: Vec<usize> = c
                    .landings
                    .iter()
                    .filter_map(|l| storey_of(&storeys, l.floor))
                    .collect();
                for &a in &ss {
                    for &b in &ss {
                        if a != b {
                            adj.entry(a).or_default().insert(b);
                        }
                    }
                }
            }
            let primary = map::first_door(&scene.references)
                .and_then(|d| {
                    chosen.iter().copied().min_by(|a, b| {
                        (storeys[*a].floor_z - d.transform.position[2])
                            .abs()
                            .total_cmp(&(storeys[*b].floor_z - d.transform.position[2]).abs())
                    })
                })
                .or_else(|| chosen.first().copied());
            let mut connected: BTreeSet<usize> = BTreeSet::new();
            if let Some(start) = primary {
                let mut q = std::collections::VecDeque::from([start]);
                connected.insert(start);
                while let Some(u) = q.pop_front() {
                    if let Some(nbrs) = adj.get(&u) {
                        for &v in nbrs {
                            if connected.insert(v) {
                                q.push_back(v);
                            }
                        }
                    }
                }
            }
            for &s in &chosen {
                let touches_win = storeys[s].floors.iter().any(|&f| floor_in_window(f));
                if connected.contains(&s) || touches_win {
                    active_storeys.insert(s);
                    for &f in &storeys[s].floors {
                        active_boxes.push((split.floors[f].min, split.floors[f].max));
                    }
                }
            }
            if let Some(rule) = &world_rule {
                for m in &rule.merged {
                    let f = &split.floors[m.floor];
                    active_boxes.push((f.min, f.max));
                }
            }
        }
        let door_on_active = |x: f32, y: f32| -> bool {
            scene.window.contains(x, y)
                || active_boxes.iter().any(|(mn, mx)| {
                    x >= mn[0] - 250.0
                        && x <= mx[0] + 250.0
                        && y >= mn[1] - 250.0
                        && y <= mx[1] + 250.0
                })
        };
        let door_points: Vec<[f64; 2]> = scene
            .cells
            .iter()
            .filter(|c| c.is_interior())
            .flat_map(|c| c.references.iter())
            .filter(|r| {
                r.teleport.is_some()
                    && !r.flags.deleted
                    && r.transform.is_finite()
                    && door_on_active(r.transform.position[0], r.transform.position[1])
            })
            .map(|r| {
                [
                    f64::from(r.transform.position[0]),
                    f64::from(r.transform.position[1]),
                ]
            })
            .collect();
        let doors_in_box = door_points.iter().all(|p| {
            frame
                .hex_of_source(p[0], p[1])
                .is_some_and(map_builder::inside_view_border)
        });
        if has_merged || !doors_in_box {
            let mut kept_tris: BTreeSet<(String, u32)> = BTreeSet::new();
            if let Some(split) = &split {
                for &s in &chosen {
                    if !active_storeys.contains(&s) {
                        continue;
                    }
                    for &f in &storeys[s].floors {
                        kept_tris.extend(split.floors[f].members.iter().cloned());
                    }
                }
                if let Some(rule) = &world_rule {
                    for m in &rule.merged {
                        kept_tris.extend(split.floors[m.floor].members.iter().cloned());
                    }
                }
            }
            let use_all_tris = kept_tris.is_empty();
            let mut points: Vec<[f64; 2]> = Vec::new();
            for cell in scene.cells.iter().filter(|c| c.is_interior()) {
                for nm in &cell.navmeshes {
                    let form = nm.form.to_string();
                    for idx in 0..nm.triangles.len() {
                        if (use_all_tris || kept_tris.contains(&(form.clone(), idx as u32)))
                            && let Some(corners) = nm.corners(idx)
                        {
                            for v in corners {
                                if v[0].is_finite() && v[1].is_finite() {
                                    points.push([f64::from(v[0]), f64::from(v[1])]);
                                }
                            }
                        }
                    }
                }
            }
            let all_in_box = !points.is_empty()
                && points.iter().all(|p| {
                    frame
                        .hex_of_source(p[0], p[1])
                        .is_some_and(map_builder::inside_view_border)
                });
            if (has_merged && !all_in_box) || !doors_in_box {
                let mut fit_points = points;
                if !doors_in_box {
                    fit_points.extend(door_points.iter().copied());
                }
                if !fit_points.is_empty() {
                    let current_units = scene.readability.units_per_hex;
                    if let Some(fit0) = crate::view_fit::fit(
                        &scene.window,
                        &scene.projection,
                        &fit_points,
                        scene.yaw.centre(),
                        scene.readability.world_yaw_deg,
                        current_units,
                    ) {
                        let needed = fit0.smallest_units_per_hex;
                        let mut active_floors: BTreeSet<usize> = BTreeSet::new();
                        if split.is_some() {
                            for &s in &chosen {
                                if active_storeys.contains(&s) {
                                    active_floors.extend(storeys[s].floors.iter().copied());
                                }
                            }
                            if let Some(rule) = &world_rule {
                                active_floors.extend(rule.merged.iter().map(|m| m.floor));
                            }
                        }
                        let crowd_cap = split.as_ref().and_then(|sp| {
                            crowded_floor_max_units(
                                sp,
                                &active_floors,
                                &all_references,
                                current_units,
                            )
                        });
                        let cap = match crowd_cap {
                            Some((max_units, count, area, floor_z)) => AutoDistrictCap {
                                max_units: max_units.min(MAX_VIEW_BOX_UNITS_PER_HEX),
                                crowd: Some((count, area, floor_z)),
                            },
                            None => AutoDistrictCap {
                                max_units: MAX_VIEW_BOX_UNITS_PER_HEX,
                                crowd: None,
                            },
                        };
                        let mut fallback_note: Option<String> = None;
                        if needed > cap.max_units {
                            match &mut ctx {
                                InteriorPlanCtx::Preplan { .. } => {
                                    return Ok(InteriorPlanOutcome::NeedsSequential);
                                }
                                InteriorPlanCtx::Live(plan) => {
                                    match try_plan_auto_interior_districts(
                                        inputs,
                                        mir,
                                        first_map,
                                        plan,
                                        &fit0,
                                        current_units,
                                        cap,
                                    )? {
                                        Some(()) => return Ok(InteriorPlanOutcome::AutoSplit),
                                        None => {
                                            fallback_note = Some(format!(
                                                "interior district split: needed {needed:.1} units_per_hex \
                                                 (> {:.0}) but no auto split \
                                                 fitted within budget; keeping single-map view fit",
                                                cap.max_units
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                        let (chosen_units, chosen_centre, extent) = if needed > current_units {
                            let next_units = needed.ceil().clamp(current_units, 280.0);
                            let probe = inputs_at(inputs, next_units);
                            let r = probe.readability()?;
                            let cal = r.map_calibration(&probe.calibration);
                            let proj = Projection::new(&cal).map_err(stage)?;
                            let w0 = MapWindow::from_center(fit0.centre_after, proj.tile_units());
                            let fit1 = crate::view_fit::fit(
                                &w0,
                                &proj,
                                &fit_points,
                                scene.yaw.centre(),
                                r.world_yaw_deg,
                                next_units,
                            )
                            .unwrap_or(fit0);
                            (next_units, fit1.centre_after, fit1.extent)
                        } else {
                            (current_units, fit0.centre_after, fit0.extent)
                        };
                        let mut fitted = if chosen_units > current_units {
                            inputs_at(inputs, chosen_units)
                        } else {
                            inputs.clone()
                        };
                        fitted.slice.map_center = Some(chosen_centre);
                        let InteriorPlanOutcome::Run(mut run, layout) = plan_interior_inner(
                            &fitted,
                            mir,
                            first_map,
                            stairs,
                            ctx.reborrow(),
                            false,
                            None,
                        )?
                        else {
                            return Err(stage(
                                "plan_interior_inner with allow_refit=false must return a run",
                            ));
                        };
                        let dx = extent[1][0] - extent[0][0];
                        let dy = extent[1][1] - extent[0][1];
                        if let Some(note) = fallback_note {
                            run.split_lines.insert(0, note);
                        }
                        run.split_lines.insert(
                            0,
                            format!(
                                "interior view fit: kept + merged storeys span {dx:.0} by {dy:.0} \
                                 units; units_per_hex {chosen_units:.0} (needed {needed:.1}), \
                                 window centred at ({:.0}, {:.0})",
                                chosen_centre[0], chosen_centre[1]
                            ),
                        );
                        return Ok(InteriorPlanOutcome::Run(run, layout));
                    }
                }
            }
        }
    }
    // The storeys this map leaves out, on maps of their own, and what stands
    // on them: off this map (and off a further map what stands elsewhere).
    let (number, further) = match district {
        Some(InteriorDistrictInput {
            layout: InteriorDistrictLayout::Shared(l),
            ..
        }) => (0, l.further.clone()),
        Some(InteriorDistrictInput {
            layout:
                InteriorDistrictLayout::Further {
                    further, number, ..
                },
            ..
        }) => (*number, Some(std::sync::Arc::clone(further))),
        _ => (
            0,
            match (&split, &world_rule) {
                (Some(split), Some(rule)) => {
                    further::of_scene(mir, &scene, split, &storeys, rule, ctx.extra_map_budget())?
                        .map(std::sync::Arc::new)
                }
                _ => None,
            },
        ),
    };
    let scene_doors: Vec<mir::Reference> = scene
        .references
        .iter()
        .filter(|r| r.teleport.is_some())
        .cloned()
        .collect();
    let mut switched_off = switched_off;
    let mut share = None;
    if let Some(further) = &further {
        let off: BTreeSet<String> = scene
            .cells
            .iter()
            .flat_map(|c| &c.references)
            .filter(|r| further.gone(number, &r.form))
            .map(|r| r.form.to_string())
            .collect();
        for cell in &mut scene.cells {
            cell.references.retain(|r| !further.gone(number, &r.form));
        }
        scene.references.retain(|r| !further.gone(number, &r.form));
        switched_off.retain(|r| !further.gone(number, &r.form));
        let groups = &mut scene.groups;
        groups.hidden.retain(|(k, _)| !off.contains(k));
        groups.left.retain(|(k, _)| !off.contains(k));
        groups.originals.retain(|k, _| !off.contains(k));
        for key in &off {
            scene.build_options.hidden.remove(key);
            options.hidden.remove(key);
        }
        share = Some(further::ShareOf {
            number,
            first: String::new(),
            elsewhere: scene
                .references
                .iter()
                .filter(|r| further.elsewhere(number, &r.form))
                .map(|r| r.form.to_string())
                .collect(),
        });
    }
    let entrance_point = own_further.and_then(|(_, map)| map.entrance);
    if let (Some((_, p)), Some(interior)) = (entrance_point, &mut scene.interior) {
        interior.entrance_near = Some([p[0], p[1]]);
        interior.entrance_from = "its first door or stair".to_owned();
    }
    let make = |stem: String,
                runs: Vec<Run>,
                lines: Vec<String>,
                entrance: Option<u8>,
                band: Option<[f32; 2]>| MapRun {
        inputs: inputs.clone(),
        stem,
        window: scene.window,
        projection: scene.projection.clone(),
        worldspace: scene.worldspace.clone(),
        sampler: GroundSampler::flat(room_floor),
        cells: scene.cells.clone(),
        builder_cells: scene.cells.clone(),
        references: scene.references.clone(),
        build_options: options.clone(),
        declutter: declutter.clone(),
        interior: scene.interior.clone(),
        footprints_on,
        split_lines: lines,
        entrance_elevation: entrance,
        runs,
        critters: Vec::new(),
        people_skipped: Vec::new(),
        groups: scene.groups.clone(),
        critter_band: band,
        readability: scene.readability.clone(),
        yaw: scene.yaw,
        calibration: scene.calibration.clone(),
        clip: scene.clip.clone(),
        view_fit: None,
        backdrop: None,
        district: None,
        routes: None,
        hub: None,
        context_run: None,
        plaza: None,
        share: share.clone(),
    };

    let mut lines = Vec::new();
    if world_usable > 0 {
        lines.push(format!(
            "usable references (a whole-world layer): {world_usable} objects whatever the declutter table says"
        ));
    }
    if let Some(rule) = &world_rule {
        lines.extend(rule.lines.iter().cloned());
    }
    if let Some(further) = further.as_ref().filter(|_| number == 0) {
        lines.extend(further.lines.iter().cloned());
    }
    if let Some(split) = &split {
        lines.push(format!(
            "storeys split: {} navmesh floors in {} storeys, {} connectors ({} of {} triangles), \
             triangles {} by shared edges",
            split.floors.len(),
            storeys.len(),
            split.connectors.len(),
            split.connector_triangles,
            split.triangles,
            if split.neighbours {
                "linked"
            } else {
                "not linked (z bands)"
            }
        ));
        for (n, storey) in storeys.iter().enumerate() {
            let floors: Vec<String> = storey
                .floors
                .iter()
                .map(|f| {
                    let f = &split.floors[*f];
                    format!("z {:.1} ({:.0} units²)", f.floor_z, f.area)
                })
                .collect();
            let status = match chosen.iter().position(|c| *c == n) {
                Some(e) => format!("; elevation {e}"),
                None => {
                    let merged_elevs: BTreeSet<usize> = world_rule
                        .as_ref()
                        .map(|r| {
                            r.merged
                                .iter()
                                .filter(|m| m.storey == n)
                                .map(|m| m.elevation)
                                .collect()
                        })
                        .unwrap_or_default();
                    let merged_count = world_rule
                        .as_ref()
                        .map(|r| r.merged.iter().filter(|m| m.storey == n).count())
                        .unwrap_or(0);
                    if own_further.is_some_and(|(_, map)| n >= map.own) {
                        "; built on another map".to_owned()
                    } else if merged_count == 0 {
                        "; left out".to_owned()
                    } else {
                        let elevs: Vec<String> =
                            merged_elevs.iter().map(|e| e.to_string()).collect();
                        if merged_count == storey.floors.len() {
                            format!("; merged onto elevation {}", elevs.join(", "))
                        } else {
                            format!(
                                "; partly merged (elevation {}); rest left out",
                                elevs.join(", ")
                            )
                        }
                    }
                }
            };
            lines.push(format!(
                "storey {n}: floor z {:.1}, {:.0} square units, navmesh floors {}{status}",
                storey.floor_z,
                storey.area,
                floors.join(", "),
            ));
        }
        for c in &split.connectors {
            let landings: Vec<String> = c
                .landings
                .iter()
                .map(|l| {
                    format!(
                        "storey {} at ({:.0}, {:.0}, {:.0})",
                        storey_of(&storeys, l.floor).map_or("-".to_owned(), |s| s.to_string()),
                        l.point[0],
                        l.point[1],
                        l.point[2]
                    )
                })
                .collect();
            lines.push(format!(
                "connector: {} triangles, z {:.0} to {:.0}, landings {}",
                c.triangles,
                c.z_range[0],
                c.z_range[1],
                if landings.is_empty() {
                    "none".to_owned()
                } else {
                    landings.join(", ")
                }
            ));
        }
    }
    if chosen.len() < 2 && own_further.is_none() {
        // One storey: today's run, at the chosen storey when one is named.
        let mut build = base_build.clone();
        let mut config = scene.slicer_config.clone();
        if let [n] = chosen.as_slice() {
            let z = storeys[*n].floor_z;
            let mut one = slice.interior_build(z);
            one.entrance_near = build.entrance_near;
            // The world rule's storey walks its floors at any height (a
            // landing joined to it is walked with it).
            if let (Some(_), Some(split)) = (&world_rule, &split) {
                one.triangles = Some(std::sync::Arc::new(
                    storeys[*n]
                        .floors
                        .iter()
                        .flat_map(|f| split.floors[*f].members.iter().cloned())
                        .collect(),
                ));
            }
            build = one;
            config.interior = Some(slice.interior_slice(z));
            lines.push(format!("one storey built: storey {n}, z {z:.1}"));
        } else if split.is_some() {
            lines.push("one storey: built as before".to_owned());
        }
        if world {
            build.clamp_levels = true;
        }
        let mut run = empty_run(
            format!("{stem} elevation 0"),
            format!("floor z {:.1}", build.floor_z),
            0,
        );
        run.tile_weight = (scene.open.standable / 2).max(16);
        run.references = scene.references.clone();
        // The world rule: the one storey's doors on a joined landing are
        // handed to the slicer on its floor.
        if let (Some(_), Some(cut)) = (&world_rule, &config.interior) {
            let doors: BTreeSet<String> = scene
                .references
                .iter()
                .filter(|r| r.teleport.is_some())
                .map(|r| r.form.to_string())
                .collect();
            let (moved, by_mesh) = doors_onto_floor(&mut run.references, &doors, cut, |r| {
                placed_bounds_z(mir, r)
            });
            if moved > 0 {
                lines.push(format!(
                    "{moved} doors stand outside the slice's height band (on a joined landing); \
                     handed to the slicer on its floor"
                ));
            }
            if by_mesh > 0 {
                lines.push(format!(
                    "{by_mesh} doors stand in the slice's height band but the height cut skips \
                     their mesh; handed to the slicer with their mesh on its floor"
                ));
            }
        }
        let floor_sampler = GroundSampler::flat(build.floor_z);
        run.terrain = Terrain::Blank(build.floor_z);
        if chosen.len() == 1 {
            // The open hexes of the chosen storey.
            let opts = map_builder::BuildOptions {
                interior: Some(build.clone()),
                ..options.clone()
            };
            let standable =
                map_builder::walk::standable_hexes(&frame, &floor_sampler, &scene.cells, &opts);
            let walkers = walkers_of(&frame, &floor_sampler, &scene.cells, &opts);
            config.open_hexes = standable.iter().copied().collect();
            run.open = OpenHexes {
                policy: OpenPolicy::Everywhere,
                standable: standable.len(),
                opened: standable.len(),
                walkers: walkers.len(),
            };
            config.landmark_walkers = Some(walkers);
        } else {
            run.open = scene.open;
        }
        run.slicer_sampler = Some(floor_sampler);
        run.slicer_config = config;
        run.interior = Some(build);
        let mut runs = vec![run];
        if let (Some(rule), Some(split)) = (&world_rule, &split) {
            lines.extend(hand_down_usable(
                mir,
                &scene,
                split,
                |floor| rule.elevation_of_floor(&storeys, floor),
                &mut runs,
                &frame,
                &BTreeMap::new(),
            )?);
        }
        let layout = InteriorLayout {
            split,
            storeys,
            world_rule,
            chosen,
            all_references,
            further,
        };
        let mut map = make(stem, runs, lines, None, None);
        settle_hidden(mir, &switched_off, &mut map);
        return Ok(InteriorPlanOutcome::Run(Box::new(map), Box::new(layout)));
    }
    let split_ref = split.as_ref().expect("storeys come from a split");
    // The entrance storey: the one nearest the entrance door's height.
    let nearest = |z: f32| {
        chosen
            .iter()
            .enumerate()
            .min_by(|a, b| {
                (storeys[*a.1].floor_z - z)
                    .abs()
                    .total_cmp(&(storeys[*b.1].floor_z - z).abs())
            })
            .map(|(e, _)| e)
    };
    // A door's elevation: with the world rule, its own storey's (or merged
    // island's) when kept; else the kept storey nearest its height.
    let door_storey = |r: &mir::Reference| -> Option<usize> {
        let rule = world_rule.as_ref()?;
        rule.door_elevations.get(&r.form.to_string()).copied()
    };
    let wing_door_refs: Vec<mir::Reference>;
    let door_refs: &[mir::Reference] = match district {
        Some(InteriorDistrictInput {
            layout: InteriorDistrictLayout::Wing { split, index, .. },
            ..
        }) => {
            wing_door_refs = all_references
                .iter()
                .filter(|r| {
                    r.teleport.is_some()
                        && !r.flags.deleted
                        && r.transform.is_finite()
                        && split.owner_of([
                            f64::from(r.transform.position[0]),
                            f64::from(r.transform.position[1]),
                        ]) == Some(*index)
                })
                .cloned()
                .collect();
            if wing_door_refs.is_empty() {
                &all_references
            } else {
                &wing_door_refs
            }
        }
        Some(InteriorDistrictInput {
            layout: InteriorDistrictLayout::Further { .. },
            ..
        })
        | None => &scene_doors,
        Some(_) => &all_references,
    };
    let entrance_door = map::first_door(door_refs);
    let entrance_elevation = match (own_further, entrance_point) {
        (Some(_), at) => at.map_or(0, |(e, _)| e),
        _ => entrance_door
            .and_then(|d| door_storey(d).or_else(|| nearest(d.transform.position[2])))
            .unwrap_or(0),
    };
    let door_elevation: BTreeMap<String, usize> = door_refs
        .iter()
        .filter(|r| r.teleport.is_some())
        .filter(|r| further.as_ref().is_none_or(|f| !f.gone(number, &r.form)))
        .filter_map(|r| {
            door_storey(r)
                .or_else(|| nearest(r.transform.position[2]))
                .map(|e| (r.form.to_string(), e))
        })
        .collect();
    let holder_elevation: BTreeMap<String, usize> =
        if scene.slicer_config.holder_references.is_empty() {
            BTreeMap::new()
        } else {
            scene
                .references
                .iter()
                .filter_map(|r| {
                    let key = r.form.to_string();
                    if !scene.slicer_config.holder_references.contains(&key) {
                        return None;
                    }
                    let e = nearest(r.transform.position[2])?;
                    Some((key, e))
                })
                .collect()
        };
    let overhead_acti_candidates: BTreeSet<mir::FormKey> = if world_rule.is_some() {
        let named = crate::cache::records_memo(
            mir,
            "referenced_refs_all",
            mir::Records::referenced_refs_all,
        )
        .map_err(stage)?;
        let records = mir.records().map_err(stage)?;
        let mut scripted: BTreeMap<String, bool> = BTreeMap::new();
        scene
            .references
            .iter()
            .filter(|r| {
                r.base_kind.as_deref() == Some("ACTI")
                    && r.teleport.is_none()
                    && !named.contains(&r.form)
            })
            .filter(|r| {
                let base = r.base.to_string();
                let has_script = match scripted.get(&base) {
                    Some(v) => *v,
                    None => {
                        let v = records
                            .base_object(&r.base)
                            .ok()
                            .flatten()
                            .is_some_and(|o| o.script.is_some());
                        scripted.insert(base, v);
                        v
                    }
                };
                !has_script
            })
            .map(|r| r.form.clone())
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut runs = Vec::new();
    for (e, n) in chosen.iter().enumerate() {
        let storey = &storeys[*n];
        let z = storey.floor_z;
        let mut build = slice.interior_build(z);
        if world {
            build.clamp_levels = true;
        }
        if e == entrance_elevation {
            build.entrance_near = match own_further {
                Some(_) => entrance_point.map(|(_, p)| [p[0], p[1]]),
                None => base_build.entrance_near,
            };
        }
        let merged_here: Vec<&MergedIsland> = world_rule
            .as_ref()
            .map(|r| r.merged.iter().filter(|m| m.elevation == e).collect())
            .unwrap_or_default();
        // The storey walks its own floors' triangles (plus any XY-disjoint
        // islands merged onto this elevation), at any height: a floor that
        // dips at a stair head (the Super-Duper Mart's upper level) is not
        // cut by the band into islands.
        let mut tris: BTreeSet<(String, u32)> = storey
            .floors
            .iter()
            .flat_map(|f| split_ref.floors[*f].members.iter().cloned())
            .collect();
        for m in &merged_here {
            tris.extend(split_ref.floors[m.floor].members.iter().cloned());
        }
        build.triangles = Some(std::sync::Arc::new(tris));
        build.islands = merged_here
            .iter()
            .map(|m| map_builder::InteriorIsland {
                min: m.own_min,
                max: m.own_max,
                floor_z: m.floor_z,
            })
            .collect();
        let mut cut = slice.interior_slice(z);
        // The world rule: the cut clears the storey's highest floor (a
        // landing joined to it holds its door), and stops under the next
        // kept storey only (a storey left out between them is cut with
        // this one, so its doors and objects stand somewhere).
        // Never into an overlapping storey directly above. An XY-disjoint
        // kept storey elsewhere in the cell does not cap this floor's wall cut.
        if let Some(above) = storeys
            .iter()
            .enumerate()
            .filter(|(s, _)| {
                world_rule.is_none()
                    || chosen.contains(s)
                    || own_further.is_some_and(|(_, map)| *s >= map.own)
            })
            .filter(|(_, g)| {
                world_rule.is_none()
                    || storey.floors.iter().any(|&fl| {
                        let lo = &split_ref.floors[fl];
                        g.floors.iter().any(|&fh| {
                            let hi = &split_ref.floors[fh];
                            hi.floor_z > z + build.above * 0.5
                                && boxes_overlap_with_margin(lo.min, lo.max, hi.min, hi.max, 0.0)
                        })
                    })
            })
            .map(|(_, g)| g.floor_z)
            .filter(|g| *g > z + build.above * 0.5)
            .min_by(f32::total_cmp)
        {
            cut.cut_height = cut.cut_height.min((above - z - 10.0).max(40.0));
            if cut.floor_band[1] >= cut.cut_height {
                cut.floor_band[1] = cut.cut_height - 1.0;
            }
        }
        let opts = map_builder::BuildOptions {
            interior: Some(build.clone()),
            ..options.clone()
        };
        let sampler = GroundSampler::flat(z);
        let standable = map_builder::walk::standable_hexes(&frame, &sampler, &scene.cells, &opts);
        let walkers = walkers_of(&frame, &sampler, &scene.cells, &opts);
        let doors: BTreeSet<String> = door_elevation
            .iter()
            .filter(|(_, g)| **g == e)
            .map(|(k, _)| k.clone())
            .collect();
        let mut config = scene.slicer_config.clone();
        if !config.holder_references.is_empty() {
            config
                .holder_references
                .retain(|k| holder_elevation.get(k) == Some(&e));
        }
        config.interior = Some(cut.clone());
        config.open_hexes = standable.iter().copied().collect();
        config.landmark_walkers = Some(walkers.clone());
        let merged_area: f32 = merged_here.iter().map(|m| m.area).sum();
        let mut run = empty_run(
            format!("{stem} elevation {e}"),
            if merged_here.is_empty() {
                format!(
                    "storey {n}: floor z {z:.1}, cut {:.0} above it, {:.0} square units",
                    cut.cut_height, storey.area
                )
            } else {
                format!(
                    "storey {n}: floor z {z:.1}, cut {:.0} above it, {:.0} square units (+ {} merged disjoint island(s), {:.0} square units)",
                    cut.cut_height,
                    storey.area,
                    merged_here.len(),
                    merged_area
                )
            },
            e as u8,
        );
        run.tile_weight = (standable.len() / 2).max(16);
        run.references = scene.references.clone();
        if !merged_here.is_empty() {
            let hex_margin = DISJOINT_MARGIN_HEXES * (scene.window.size / 200.0);
            let island_cuts: Vec<(&MergedIsland, f32)> = merged_here
                .iter()
                .map(|m| {
                    let mut m_cut = slice.interior_slice(m.floor_z).cut_height;
                    if let Some(above) = split_ref
                        .floors
                        .iter()
                        .enumerate()
                        .filter(|(fi, f)| {
                            *fi != m.floor
                                && f.floor_z > m.floor_z + build.above * 0.5
                                && boxes_overlap_with_margin(m.min, m.max, f.min, f.max, hex_margin)
                        })
                        .map(|(_, f)| f.floor_z)
                        .min_by(f32::total_cmp)
                    {
                        m_cut = m_cut.min((above - m.floor_z - 10.0).max(40.0));
                    }
                    (*m, m_cut)
                })
                .collect();
            let mut shifted = 0usize;
            let mut pruned = 0usize;
            let mut next_refs = Vec::with_capacity(run.references.len());
            for mut r in run.references {
                let [rx, ry, rz] = r.transform.position;
                let key = r.form.to_string();
                let is_assigned_door = r.teleport.is_some() && doors.contains(&key);
                if let Some((island, m_cut)) = island_cuts.iter().find(|(m, _)| m.contains(rx, ry))
                {
                    let dz = rz - island.floor_z;
                    if dz < cut.floor_band[0] || dz >= *m_cut {
                        if is_assigned_door {
                            r.transform.position[2] = cut.floor_z;
                            shifted += 1;
                            next_refs.push(r);
                        } else {
                            pruned += 1;
                        }
                        continue;
                    }
                    let new_z = if dz < cut.cut_height {
                        cut.floor_z + dz
                    } else if scene.build_options.interactive.contains(&key)
                        || matches!(
                            r.base_kind.as_deref(),
                            Some("DOOR" | "CONT" | "TERM" | "ACTI" | "TACT" | "FURN")
                        )
                    {
                        cut.floor_z
                    } else {
                        cut.floor_z + dz * (cut.cut_height / *m_cut).min(1.0)
                    };
                    r.transform.position[2] = new_z;
                    shifted += 1;
                }
                next_refs.push(r);
            }
            run.references = next_refs;
            if shifted > 0 || pruned > 0 {
                lines.push(format!(
                    "elevation {e}: merged disjoint island(s) shifted {shifted} references onto \
                     their local floor Z ({pruned} off-band references left out)"
                ));
            }
        }
        if world_rule.is_some() {
            let (moved, by_mesh) = doors_onto_floor(&mut run.references, &doors, &cut, |r| {
                placed_bounds_z(mir, r)
            });
            if moved > 0 {
                lines.push(format!(
                    "elevation {e}: {moved} doors of the storey stand outside its slice's height \
                     band (on a joined landing); handed to the slicer on its floor"
                ));
            }
            if by_mesh > 0 {
                lines.push(format!(
                    "elevation {e}: {by_mesh} doors of the storey stand in its slice's height \
                     band but the height cut skips their mesh; handed to the slicer with their \
                     mesh on its floor"
                ));
            }
            let dropped_overhead = drop_overhead_unscripted_activators(
                &mut run.references,
                &overhead_acti_candidates,
                &cut,
                |r| placed_bounds_z(mir, r),
            );
            if dropped_overhead > 0 {
                lines.push(format!(
                    "elevation {e}: {dropped_overhead} unscripted ceiling activator(s) above \
                     hang clearance left off the floor"
                ));
            }
        }
        run.slicer_sampler = Some(sampler);
        run.slicer_config = config;
        run.terrain = Terrain::Blank(z);
        run.interior = Some(build);
        run.open = OpenHexes {
            policy: OpenPolicy::Everywhere,
            standable: standable.len(),
            opened: standable.len(),
            walkers: walkers.len(),
        };
        run.doors = Some(doors);
        if e > 0 {
            let below = storeys[chosen[e - 1]].floor_z;
            run.context = context_plan(
                &scene.readability,
                &walkers,
                e - 1,
                f64::from(z - below) / f64::from(scene.projection.storey_units()),
                format!("the storey's floor z {z:.1} over the one below at z {below:.1}"),
            );
        }
        runs.push(run);
    }
    if let Some(rule) = &world_rule {
        lines.extend(one_elevation_each(
            mir,
            &scene.slicer_config,
            &scene.references,
            || {
                walked_surfaces(&scene, split_ref, |floor| {
                    rule.elevation_of_floor(&storeys, floor)
                })
            },
            &mut runs,
        ));
        lines.extend(hand_down_usable(
            mir,
            &scene,
            split_ref,
            |floor| rule.elevation_of_floor(&storeys, floor),
            &mut runs,
            &frame,
            &door_elevation,
        )?);
    }
    // Stairs: each connector's landings on two kept storeys (or merged islands).
    let mut seen: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut count = 0;
    for connector in &split_ref.connectors {
        let mut ends: Vec<(usize, [f32; 3])> = connector
            .landings
            .iter()
            .filter_map(|l| {
                let e = match &world_rule {
                    Some(rule) => rule.elevation_of_floor(&storeys, l.floor)?,
                    None => {
                        let s = storey_of(&storeys, l.floor)?;
                        chosen.iter().position(|c| *c == s)?
                    }
                };
                Some((e, l.point))
            })
            .collect();
        ends.sort_by_key(|(e, _)| *e);
        ends.dedup_by_key(|(e, _)| *e);
        for pair in ends.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let n = seen.entry((a.0, b.0)).or_default();
            *n += 1;
            let label = if *n == 1 {
                format!("{stem} stairs {}-{}", a.0, b.0)
            } else {
                format!("{stem} stairs {}-{} #{n}", a.0, b.0)
            };
            stairs.push(map_builder::StairLink {
                label,
                ends: [
                    map_builder::Landing {
                        map: first_map,
                        elevation: a.0 as u8,
                        point: a.1,
                    },
                    map_builder::Landing {
                        map: first_map,
                        elevation: b.0 as u8,
                        point: b.1,
                    },
                ],
            });
            count += 1;
        }
    }
    // A whole-world layer: kept storeys no stair joins (the storeys between
    // them on the connectors' way were left out) get a stair across them
    // (`bridge_storeys`).
    // With further maps the stairs lead over those ([`further`]).
    if world && further.is_none() {
        let mut doors_on: Vec<Vec<[f32; 3]>> = vec![Vec::new(); chosen.len()];
        for r in door_refs {
            if let Some(&e) = door_elevation.get(&r.form.to_string())
                && e < doors_on.len()
            {
                doors_on[e].push(r.transform.position);
            }
        }
        for (a, b, label) in bridge_storeys(split_ref, &storeys, &chosen, &seen, &doors_on) {
            lines.push(format!(
                "stair across left-out storeys: elevation {} to {} ({label})",
                a.0, b.0
            ));
            stairs.push(map_builder::StairLink {
                label: format!("{stem} stairs {}-{} across", a.0, b.0),
                ends: [
                    map_builder::Landing {
                        map: first_map,
                        elevation: a.0 as u8,
                        point: a.1,
                    },
                    map_builder::Landing {
                        map: first_map,
                        elevation: b.0 as u8,
                        point: b.1,
                    },
                ],
            });
            count += 1;
        }
    }
    lines.push(format!(
        "{} storeys as elevations 0 to {} (entrance on {entrance_elevation}); {count} stairs between them",
        chosen.len(),
        chosen.len() - 1
    ));
    let layout = InteriorLayout {
        split,
        storeys,
        world_rule,
        chosen,
        all_references,
        further,
    };
    let mut map = make(stem, runs, lines, Some(entrance_elevation as u8), None);
    settle_hidden(mir, &switched_off, &mut map);
    Ok(InteriorPlanOutcome::Run(Box::new(map), Box::new(layout)))
}

/// One end of a stair: the elevation and the landing's source point.
type StairEnd = (usize, [f32; 3]);

/// Stairs across left-out storeys (a whole-world layer's storey rule):
/// kept storeys (`chosen`, by elevation) that no stair joins, directly
/// (`direct`: the elevation pairs a connector's landings join) or through
/// other kept storeys, while the connectors join them through storeys
/// left out (a stair hall of several flights, of which at most three
/// storeys are kept). Each one joins two groups of kept storeys by the
/// fewest connectors through left-out storeys only: from the first
/// connector's landing on the kept storey it leaves to the last one's on
/// the kept storey it reaches. Repeated until no such way is left; lower
/// elevations first. Each with a label naming the storeys crossed.
fn bridge_storeys(
    split: &map_builder::storeys::StoreySplit,
    storeys: &[Storey],
    chosen: &[usize],
    direct: &BTreeMap<(usize, usize), usize>,
    doors_on: &[Vec<[f32; 3]>],
) -> Vec<(StairEnd, StairEnd, String)> {
    // Directed edges between storeys, keeping every connector's landing pair
    // so an elevation with teleport doors picks the landing nearest a door.
    type LandingPair = ([f32; 3], [f32; 3]);
    let mut edges: BTreeMap<(usize, usize), Vec<LandingPair>> = BTreeMap::new();
    for c in &split.connectors {
        let ends: Vec<(usize, [f32; 3])> = c
            .landings
            .iter()
            .filter_map(|l| Some((storey_of(storeys, l.floor)?, l.point)))
            .collect();
        for a in &ends {
            for b in &ends {
                if a.0 != b.0 {
                    edges.entry((a.0, b.0)).or_default().push((a.1, b.1));
                }
            }
        }
    }
    let pick_near_door = |points: &[LandingPair], elev: usize, take_second: bool| {
        let pick = |pair: &LandingPair| if take_second { pair.1 } else { pair.0 };
        let doors = doors_on.get(elev).map(Vec::as_slice).unwrap_or(&[]);
        if doors.is_empty() {
            return pick(&points[0]);
        }
        points
            .iter()
            .map(pick)
            .min_by(|a, b| {
                let d = |p: [f32; 3]| {
                    doors
                        .iter()
                        .map(|door| (p[0] - door[0]).hypot(p[1] - door[1]))
                        .fold(f32::INFINITY, f32::min)
                };
                d(*a).total_cmp(&d(*b))
            })
            .unwrap_or_else(|| pick(&points[0]))
    };
    let elevation_of = |s: usize| chosen.iter().position(|c| *c == s);
    // Groups of kept elevations joined by stairs already.
    let mut group: Vec<usize> = (0..chosen.len()).collect();
    fn root(group: &mut [usize], e: usize) -> usize {
        let mut r = e;
        while group[r] != r {
            r = group[r];
        }
        group[e] = r;
        r
    }
    for (a, b) in direct.keys() {
        let (ra, rb) = (root(&mut group, *a), root(&mut group, *b));
        group[ra.max(rb)] = ra.min(rb);
    }
    let mut out = Vec::new();
    loop {
        let mut best: Option<(usize, StairEnd, StairEnd, Vec<usize>)> = None;
        for (start, &from) in chosen.iter().enumerate() {
            let home = root(&mut group, start);
            // Breadth first from the kept storey through left-out storeys.
            let mut prev: BTreeMap<usize, usize> = BTreeMap::new();
            let mut queue = std::collections::VecDeque::from([from]);
            prev.insert(from, usize::MAX);
            let mut found = None;
            while let Some(s) = queue.pop_front() {
                for (&(from, to), _) in edges.range((s, 0)..(s + 1, 0)) {
                    debug_assert_eq!(from, s);
                    if prev.contains_key(&to) {
                        continue;
                    }
                    prev.insert(to, s);
                    match elevation_of(to) {
                        Some(e) if root(&mut group, e) != home => {
                            found = Some(to);
                            break;
                        }
                        Some(_) => {}
                        None => queue.push_back(to),
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            let Some(target) = found else { continue };
            let mut path = vec![target];
            while let Some(&p) = prev.get(path.last().unwrap_or(&target)) {
                if p == usize::MAX {
                    break;
                }
                path.push(p);
            }
            path.reverse();
            let (Some(first), Some(last)) = (
                edges.get(&(path[0], path[1])),
                edges.get(&(path[path.len() - 2], path[path.len() - 1])),
            ) else {
                continue;
            };
            let end_e = elevation_of(target).unwrap_or(start);
            let a = (start, pick_near_door(first, start, false));
            let b = (end_e, pick_near_door(last, end_e, true));
            if best.as_ref().is_none_or(|(n, ..)| path.len() < *n) {
                best = Some((path.len(), a, b, path));
            }
        }
        let Some((_, a, b, path)) = best else { break };
        let (ra, rb) = (root(&mut group, a.0), root(&mut group, b.0));
        group[ra.max(rb)] = ra.min(rb);
        let crossed: Vec<String> = path[1..path.len() - 1]
            .iter()
            .map(|s| format!("z {:.1}", storeys[*s].floor_z))
            .collect();
        let (a, b) = if a.0 <= b.0 { (a, b) } else { (b, a) };
        out.push((
            a,
            b,
            format!("across the storeys left out at {}", crossed.join(", ")),
        ));
    }
    out
}

/// Floors of one height: a storey.
#[derive(Debug, Clone, PartialEq)]
struct Storey {
    /// The largest floor's height, and the floors (split indices).
    floor_z: f32,
    area: f32,
    floors: Vec<usize>,
}

/// Groups the split's floors into storeys: largest first, a floor joins
/// the first storey whose band (`below`, `above` around its height) holds
/// its height; storeys sorted by height.
fn group_floors(
    split: &map_builder::storeys::StoreySplit,
    options: &map_builder::storeys::SplitOptions,
) -> Vec<Storey> {
    let mut order: Vec<usize> = (0..split.floors.len()).collect();
    order.sort_by(|a, b| {
        split.floors[*b]
            .area
            .total_cmp(&split.floors[*a].area)
            .then(a.cmp(b))
    });
    let mut storeys: Vec<Storey> = Vec::new();
    for f in order {
        let z = split.floors[f].floor_z;
        match storeys
            .iter_mut()
            .find(|s| z >= s.floor_z - options.below && z <= s.floor_z + options.above)
        {
            Some(s) => {
                s.floors.push(f);
                s.area += split.floors[f].area;
            }
            None => storeys.push(Storey {
                floor_z: z,
                area: split.floors[f].area,
                floors: vec![f],
            }),
        }
    }
    for s in &mut storeys {
        s.floors.sort_unstable();
    }
    storeys.sort_by(|a, b| a.floor_z.total_cmp(&b.floor_z));
    storeys
}

fn storey_of(storeys: &[Storey], floor: usize) -> Option<usize> {
    storeys.iter().position(|s| s.floors.contains(&floor))
}

/// Kinds whose references are gameplay objects of a multi-level exterior
/// whatever they carry ([`is_level_gameplay_ref`]): talking activators,
/// terminals and containers.
const LEVEL_GAMEPLAY_KINDS: [&str; 3] = ["TACT", "TERM", "CONT"];

/// Kinds whose references are gameplay objects of a multi-level exterior
/// only when usable ([`usable_furnishings`]): an activator or furniture
/// that nothing runs or names is scenery, and keeps scenery's placement.
const LEVEL_USABLE_KINDS: [&str; 2] = ["ACTI", "FURN"];

/// The activators and furniture of `references` that are usable: their
/// base carries a script, or a script, quest, terminal or package names the
/// reference (`Records::referenced_refs_all`). The builder's interactive
/// set and the slicer's pinned objects hold every activator by its kind,
/// so neither tells a usable one from a decorative one.
fn usable_furnishings(
    mir: &Mir,
    references: &[mir::Reference],
) -> Result<BTreeSet<String>, ConvertError> {
    let candidates: Vec<&mir::Reference> = references
        .iter()
        .filter(|r| LEVEL_USABLE_KINDS.contains(&r.base_kind.as_deref().unwrap_or("")))
        .collect();
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let named = crate::cache::records_memo(
        mir,
        "referenced_refs_all",
        mir::Records::referenced_refs_all,
    )
    .map_err(stage)?;
    let records = mir.records().map_err(stage)?;
    let mut scripted: BTreeMap<&mir::FormKey, bool> = BTreeMap::new();
    let mut usable = BTreeSet::new();
    for r in candidates {
        let has_script = *scripted.entry(&r.base).or_insert_with(|| {
            records
                .base_object(&r.base)
                .ok()
                .flatten()
                .is_some_and(|o| o.script.is_some())
        });
        if has_script || named.contains(&r.form) {
            usable.insert(r.form.to_string());
        }
    }
    Ok(usable)
}

/// Whether a reference of a multi-level exterior is a gameplay reference,
/// placed on exactly one level: a teleport door, an item, door or
/// container kind (`plain_kinds`), a script holder (`holders`), a talking
/// activator or terminal, an activator or furniture only when `usable`
/// holds it, and any other reference the slicer pins as an object
/// (`objects`, a scripted reference of another kind). Everything else is
/// scenery: level 0 draws it, as does the level it stands on.
fn is_level_gameplay_ref(
    r: &mir::Reference,
    key: &str,
    plain_kinds: &BTreeSet<&str>,
    objects: &BTreeSet<String>,
    holders: &BTreeSet<String>,
    usable: &BTreeSet<String>,
) -> bool {
    let kind = r.base_kind.as_deref().unwrap_or("");
    if r.teleport.is_some() || plain_kinds.contains(kind) || holders.contains(key) {
        return true;
    }
    if LEVEL_USABLE_KINDS.contains(&kind) {
        return usable.contains(key);
    }
    LEVEL_GAMEPLAY_KINDS.contains(&kind) || objects.contains(key)
}

/// The levels holding markers (references without a model), by the cell
/// that holds them, for the marker-connected fallback of
/// [`assign_gameplay_levels`]: only levels joined to the entrance's
/// (`connected`) count.
struct MarkerLevels {
    /// The first cell (in scene order) holding each reference.
    cell_of: BTreeMap<mir::FormKey, usize>,
    /// Per cell, the connected levels its markers stand on.
    cells: Vec<BTreeSet<u8>>,
    /// The window's: every cell's, else every connected level.
    window: BTreeSet<u8>,
}

impl MarkerLevels {
    fn of(
        cells: &[CellDoc],
        connected: &BTreeSet<u8>,
        level_of: impl Fn([f32; 3]) -> Option<u8>,
    ) -> Self {
        let mut cell_of = BTreeMap::new();
        let mut per_cell = Vec::with_capacity(cells.len());
        for (i, c) in cells.iter().enumerate() {
            let mut found = BTreeSet::new();
            for r in &c.references {
                cell_of.entry(r.form.clone()).or_insert(i);
                if r.model.is_none()
                    && let Some(level) = level_of(r.transform.position)
                    && connected.contains(&level)
                {
                    found.insert(level);
                }
            }
            per_cell.push(found);
        }
        let mut window: BTreeSet<u8> = per_cell.iter().flatten().copied().collect();
        if window.is_empty() {
            window = connected.clone();
        }
        Self {
            cell_of,
            cells: per_cell,
            window,
        }
    }

    /// The marker levels of the cell holding `form`; the window's when no
    /// cell holds it or its cell has no marker on a connected level.
    fn near(&self, form: &mir::FormKey) -> &BTreeSet<u8> {
        self.cell_of
            .get(form)
            .and_then(|&i| self.cells.get(i))
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.window)
    }
}

/// What [`assign_gameplay_levels`] reads of a level split.
trait LevelLookup {
    /// The height-bounded surface level near a point.
    fn near_surface(&self, p: [f32; 3]) -> Option<u8>;
    /// The level above 0 that drew a reference before each gameplay
    /// reference had one level (level 0 drew every reference too); 0 when
    /// only level 0 drew it.
    fn previous(&self, p: [f32; 3], teleport: bool) -> u8;
    /// The level of the highest surface under a point, at or below it (at
    /// any height under it): the deck it stands over.
    fn over(&self, p: [f32; 3]) -> Option<u8>;
    /// The levels' totals.
    fn summaries(&self) -> &[map_builder::levels::LevelSummary];
}

impl LevelLookup for map_builder::levels::LevelSplit {
    fn near_surface(&self, p: [f32; 3]) -> Option<u8> {
        self.level_of_point(p)
    }

    fn previous(&self, p: [f32; 3], teleport: bool) -> u8 {
        if teleport {
            self.legacy_level_of_point(p).unwrap_or(0)
        } else {
            self.reference_level(p).unwrap_or(0)
        }
    }

    fn over(&self, p: [f32; 3]) -> Option<u8> {
        self.reference_level(p)
    }

    fn summaries(&self) -> &[map_builder::levels::LevelSummary] {
        &self.levels
    }
}

/// What [`assign_gameplay_levels`] decided.
struct GameplayLevels {
    /// Each gameplay reference's one level.
    levels: BTreeMap<String, u8>,
    /// One report line per gameplay reference whose placement changed.
    lines: Vec<String>,
    /// Gameplay references no longer drawn on level 0.
    off_ground: usize,
}

/// The one level of each gameplay reference (`is_gameplay`) of a
/// multi-level exterior: the height-bounded surface near it, else the
/// upper level (above 0) whose surface is the highest under it, at any
/// height below it, when its cell's markers stand on that level (it stands
/// on something on that deck: `over-deck`, Wave N+7), else the level nearest
/// its height (within `clearance` of the level's height range) among the
/// levels that hold markers of its cell (`markers`), else level 0.
///
/// A level no transition joins to the entrance's (`linked`) and that holds
/// no teleport door is reached by no walker (a deck the source reaches by a
/// jump, or by stairs outside the window): a gameplay reference that would
/// stand there takes the linked level nearest its height instead (ties: the
/// lower), as it was drawn on level 0 before each gameplay reference had one
/// level (`unlinked level k`, Wave N+7).
///
/// A line reports each one whose placement changed: before, level 0 drew it
/// and so did the level above it stood on, if any.
fn assign_gameplay_levels<'m>(
    split: &impl LevelLookup,
    references: &[mir::Reference],
    is_gameplay: impl Fn(&mir::Reference, &str) -> bool,
    markers: impl Fn(&mir::Reference) -> &'m BTreeSet<u8>,
    linked: &BTreeSet<u8>,
    clearance: f32,
) -> GameplayLevels {
    let gap = |s: &map_builder::levels::LevelSummary, z: f32| {
        (s.z_range[0] - z).max(z - s.z_range[1]).max(0.0)
    };
    let mut chosen: Vec<(&mir::Reference, String, u8, String)> = Vec::new();
    for r in references {
        let key = r.form.to_string();
        if !is_gameplay(r, &key) {
            continue;
        }
        let pos = r.transform.position;
        let (target, reason) = if let Some(level) = split.near_surface(pos) {
            (level, "near-surface")
        } else if let Some(level) = split
            .over(pos)
            .filter(|&k| k > 0 && markers(r).contains(&k))
        {
            (level, "over-deck")
        } else {
            let near = markers(r);
            let fallback = split
                .summaries()
                .iter()
                .filter(|s| near.contains(&s.level) && gap(s, pos[2]) <= clearance)
                .min_by(|a, b| {
                    gap(a, pos[2])
                        .total_cmp(&gap(b, pos[2]))
                        .then(a.level.cmp(&b.level))
                })
                .map(|s| s.level);
            match fallback {
                Some(level) => (level, "marker-connected"),
                None => (0, "default"),
            }
        };
        chosen.push((r, key, target, reason.to_owned()));
    }
    // Levels a walker reaches: joined to the entrance's, or holding a door.
    let mut reached = linked.clone();
    reached.extend(
        chosen
            .iter()
            .filter(|(r, ..)| r.teleport.is_some())
            .map(|(_, _, level, _)| *level),
    );
    let mut levels = BTreeMap::new();
    let mut lines = Vec::new();
    let mut off_ground = 0usize;
    for (r, key, mut target, mut reason) in chosen {
        let pos = r.transform.position;
        if !reached.contains(&target)
            && let Some(level) = split
                .summaries()
                .iter()
                .filter(|s| linked.contains(&s.level))
                .min_by(|a, b| {
                    gap(a, pos[2])
                        .total_cmp(&gap(b, pos[2]))
                        .then(a.level.cmp(&b.level))
                })
                .map(|s| s.level)
        {
            reason = format!("unlinked level {target}, {reason} there");
            target = level;
        }
        levels.insert(key.clone(), target);
        if target != 0 {
            off_ground += 1;
        }
        let old = split.previous(pos, r.teleport.is_some());
        if target != 0 || old != 0 {
            let kind = r.base_kind.as_deref().unwrap_or("REF");
            let before = if old == 0 {
                "level 0".to_owned()
            } else {
                format!("levels 0 and {old}")
            };
            lines.push(format!(
                "level assignment: {key} placed on level {target} ({reason}; z={:.0}; {kind}; \
                 before on {before})",
                pos[2]
            ));
        }
    }
    lines.sort();
    GameplayLevels {
        levels,
        lines,
        off_ground,
    }
}

/// Whether a reference belongs in a whole-world layer's interactive set
/// and whether the slicer should pin it as one scenery sprite
/// (`world_objects`, contracts 14.4 & 12.4).
///
/// Furniture (`FURN`) follows Target B's interaction rule (`contracts 12.4`,
/// `backdrop_stage::interaction`): only a furniture reference whose base
/// carries a script or that a quest or script names (`in_activation`) stays
/// an interactive scenery object. Unscripted decorative or AI-package-only
/// chairs, stools and beds remain off the blocking object list (matching
/// rendered Target B in `--logic-only` too), while their projected hexes
/// stay in `map-placements.json` `markers` for AI packages.
fn world_object_usable(
    kind: &str,
    has_script: bool,
    in_named: bool,
    in_activation: bool,
    is_plain: bool,
    has_teleport: bool,
) -> (bool, bool) {
    let usable_kinds = ["ACTI", "TACT", "TERM", "CONT"];
    let usable = if kind == "FURN" {
        has_script || in_activation || has_teleport
    } else {
        in_named || has_script || usable_kinds.contains(&kind) || is_plain
    };
    if !usable {
        return (false, false);
    }
    let pin = (!is_plain
        && (usable_kinds.contains(&kind) || has_script || (kind == "FURN" && in_activation)))
        || has_teleport;
    (true, pin)
}

/// A whole-world layer's usable references (contracts 14.4, "Usable
/// objects"): every reference of the scene that a script, quest, terminal
/// or package names (`Records::referenced_refs_all`), whose base carries a
/// script, or whose base is an activator, talking activator, terminal,
/// container or an item or door kind joins the builder's interactive set (a
/// logic-only build places exactly that set); furniture (`FURN`) joins only
/// when scripted or named by a quest or script (`activation_named`, matching
/// Target B's `contracts 12.4` rule so unscripted seating does not block
/// floors while its position remains in `markers`). Every kept reference
/// that is not an item, door or container is pinned as one scenery sprite of
/// the slicer (`SlicerConfig::object_references`): never flattened, sliced
/// into wall strips or cut into landmark pieces, so that it gets its own
/// usable prototype as a hub build gives it. A teleport door that carries a
/// script or that a script names keeps a hex to stand on beside its grid
/// (`BuildOptions::door_stands`). How many references it named.
fn world_objects(mir: &Mir, scene: &mut map::Scene) -> Result<usize, ConvertError> {
    let named = crate::cache::records_memo(
        mir,
        "referenced_refs_all",
        mir::Records::referenced_refs_all,
    )
    .map_err(stage)?;
    let activation = crate::backdrop_stage::activation_named(mir);
    let records = mir.records().map_err(stage)?;
    let mut scripted: BTreeMap<String, bool> = BTreeMap::new();
    let config = &scene.slicer_config;
    let plain_kinds: BTreeSet<&str> = config
        .item_kinds
        .iter()
        .chain(config.door_kinds.iter())
        .chain(config.container_kinds.iter())
        .map(String::as_str)
        .collect();
    let holder_kinds = ["ACTI", "TACT", "TERM", "CONT", "FURN"];
    let mut stands = BTreeSet::new();
    let mut interactive = BTreeSet::new();
    let mut objects = BTreeSet::new();
    let mut holders = BTreeSet::new();
    let mut named_objects = BTreeSet::new();
    let mut holds_code: BTreeMap<String, bool> = BTreeMap::new();
    for r in &scene.references {
        let kind = r.base_kind.as_deref().unwrap_or("");
        let base = r.base.to_string();
        // A trigger volume or meshless usable record whose script runs no
        // trigger block (a code box) is placed as an object of its own, so
        // that its script runs.
        if r.trigger_volume || (r.model.is_none() && holder_kinds.contains(&kind)) {
            let holder = match holds_code.get(&base) {
                Some(v) => *v,
                None => {
                    let source = records
                        .base_object(&r.base)
                        .ok()
                        .flatten()
                        .and_then(|o| o.script)
                        .and_then(|s| records.script_source(&s).ok().flatten());
                    let v = source.as_deref().is_some_and(script_holder);
                    holds_code.insert(base.clone(), v);
                    v
                }
            };
            if holder {
                let key = r.form.to_string();
                holders.insert(key.clone());
                interactive.insert(key);
                continue;
            }
        }
        let has_script = match scripted.get(&base) {
            Some(v) => *v,
            None => {
                let v = records
                    .base_object(&r.base)
                    .ok()
                    .flatten()
                    .is_some_and(|o| o.script.is_some());
                scripted.insert(base, v);
                v
            }
        };
        let (usable, pin) = world_object_usable(
            kind,
            has_script,
            named.contains(&r.form),
            activation.contains(&r.form),
            plain_kinds.contains(kind),
            r.teleport.is_some(),
        );
        if !usable {
            continue;
        }
        let key = r.form.to_string();
        // A door whose own script runs when used, or that a script names,
        // keeps a hex to stand on beside it.
        if r.teleport.is_some() && (has_script || named.contains(&r.form)) {
            stands.insert(key.clone());
        }
        // Pinned for the slicer: a reference of a usable kind or carrying a
        // script that is not an item, door or container, and every teleport
        // door (no model path pattern drops it). One a script only names (a
        // marker, a static) is not pinned: the slicer's own rules keep a
        // marker off the map and a static where it was.
        if pin {
            objects.insert(key.clone());
        }
        // An item, door or container that a script names (a chest a quest
        // stage enables) is placed even when it starts disabled.
        if plain_kinds.contains(kind) && named.contains(&r.form) {
            named_objects.insert(key.clone());
        }
        interactive.insert(key);
    }
    let n = interactive.len();
    scene.named_objects.extend(named_objects);
    scene.build_options.interactive.extend(interactive);
    scene.slicer_config.object_references.extend(objects);
    scene.slicer_config.holder_references.extend(holders);
    scene.build_options.door_stands.extend(stands);
    let doors = state_doors(mir, &scene.references)?;
    scene.build_options.state_doors.extend(doors);
    Ok(n)
}

/// The references whose open state a script reads (contracts 14.47): one a
/// script names in `<name>.GetOpenState`, one whose own script asks for its
/// state, and the linked reference of one whose script asks for any. The
/// builder takes the doors among them (`BuildOptions::state_doors`).
fn state_doors(mir: &Mir, references: &[mir::Reference]) -> Result<BTreeSet<String>, ConvertError> {
    let named = crate::cache::records_memo(mir, "open_state_reads", |records| {
        let mut names = BTreeSet::new();
        for script in records.scripts()? {
            names.extend(open_state_reads(script.source.as_deref().unwrap_or("")));
        }
        for (_, _, source) in records.embedded_scripts()? {
            names.extend(open_state_reads(&source));
        }
        Ok(names)
    })
    .map_err(stage)?;
    let records = mir.records().map_err(stage)?;
    let mut reads: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = BTreeSet::new();
    for r in references {
        let own = reads.entry(r.base.to_string()).or_insert_with(|| {
            records
                .base_object(&r.base)
                .ok()
                .flatten()
                .and_then(|o| o.script)
                .and_then(|s| records.script_source(&s).ok().flatten())
                .map(|source| open_state_reads(&source))
                .unwrap_or_default()
        });
        let by_name = r
            .editor_id
            .as_ref()
            .is_some_and(|e| named.contains(&e.to_ascii_lowercase()));
        if by_name || own.iter().any(String::is_empty) {
            out.insert(r.form.to_string());
        }
        if let Some(linked) = &r.linked_ref
            && !own.is_empty()
        {
            out.insert(linked.to_string());
        }
    }
    Ok(out)
}

/// What the `GetOpenState` calls of one script source are made on,
/// lowercase; empty for a call on the script's own object. A comment (from
/// `;`) holds none.
fn open_state_reads(source: &str) -> Vec<String> {
    source
        .lines()
        .flat_map(|line| {
            let code = line.split(';').next().unwrap_or("").to_ascii_lowercase();
            code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .filter_map(|word| match word.strip_suffix("getopenstate")? {
                    "" => Some(String::new()),
                    on => on.strip_suffix('.').map(str::to_owned),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether a script's source only holds code (`world_objects`): it has a
/// block, and none of them is a trigger block (`OnTrigger`,
/// `OnTriggerEnter`, `OnTriggerLeave`).
fn script_holder(source: &str) -> bool {
    let mut blocks = 0;
    for line in source.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        if !words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("begin"))
        {
            continue;
        }
        let event = words.next().unwrap_or("").to_ascii_lowercase();
        if event.starts_with("ontrigger") {
            return false;
        }
        blocks += 1;
    }
    blocks > 0
}

/// The world rule: every teleport door of `doors` (this elevation's)
/// standing outside the slice's height band (on a landing joined to the
/// storey, above its cut or under its floor) is handed to the slicer on the
/// storey's floor, at `z`, so that it is placed and linked; the source's
/// own height stays in every other use. A door whose origin stands in the
/// band but whose placed mesh (`bounds_z`: its lowest and highest point)
/// the slice's height cut skips (wholly above the cut, hanging from it, or
/// wholly under the floor band: an invisible load door whose effect mesh
/// floats over its origin) is handed over too, its mesh's lowest point on
/// the floor (Wave N+7, `layer-16`). How many were moved: by their origin,
/// and by their mesh.
fn doors_onto_floor(
    references: &mut [mir::Reference],
    doors: &BTreeSet<String>,
    cut: &map_slicer::InteriorSlice,
    bounds_z: impl Fn(&mir::Reference) -> Option<[f32; 2]>,
) -> (usize, usize) {
    let lo = cut.floor_z + cut.floor_band[0];
    let hi = cut.floor_z + cut.cut_height;
    let (mut moved, mut by_mesh) = (0, 0);
    for r in references
        .iter_mut()
        .filter(|r| r.teleport.is_some() && doors.contains(&r.form.to_string()))
    {
        let z = r.transform.position[2];
        if z < lo || z >= hi {
            r.transform.position[2] = cut.floor_z;
            moved += 1;
        } else if let Some([b_lo, b_hi]) = bounds_z(r)
            && b_lo.is_finite()
            && b_hi.is_finite()
            && cut_skips(cut, [b_lo, b_hi])
        {
            r.transform.position[2] = cut.floor_z + (z - b_lo);
            by_mesh += 1;
        }
    }
    (moved, by_mesh)
}

/// Removes unscripted, unreferenced `ACTI` ceiling fixtures whose entire placed
/// mesh hangs above the storey's `hang_clearance` (e.g. ceiling lights mounted
/// under a room ceiling slightly below `cut_height`). Without this, `world_objects`
/// pins every `ACTI` as a blocking floor object even when it hangs overhead.
fn drop_overhead_unscripted_activators(
    references: &mut Vec<mir::Reference>,
    candidates: &BTreeSet<mir::FormKey>,
    cut: &map_slicer::InteriorSlice,
    bounds_z: impl Fn(&mir::Reference) -> Option<[f32; 2]>,
) -> usize {
    if candidates.is_empty() {
        return 0;
    }
    let before = references.len();
    references.retain(|r| {
        if !candidates.contains(&r.form) {
            return true;
        }
        let Some([b_lo, _]) = bounds_z(r) else {
            return true;
        };
        !(b_lo.is_finite() && b_lo - cut.floor_z > cut.hang_clearance)
    });
    before - references.len()
}

/// The walked triangles of an interior's floors, each with the elevation
/// built from it.
fn walked_surfaces(
    scene: &map::Scene,
    split: &map_builder::storeys::StoreySplit,
    elevation_of: impl Fn(usize) -> Option<usize>,
) -> Vec<crate::handdown::Surface> {
    let mut surfaces = Vec::new();
    let floor_of: BTreeMap<(&str, u32), usize> = split
        .floors
        .iter()
        .enumerate()
        .flat_map(|(n, f)| f.members.iter().map(move |(k, i)| ((k.as_str(), *i), n)))
        .collect();
    for cell in &scene.cells {
        for navmesh in &cell.navmeshes {
            let form = navmesh.form.to_string();
            for i in 0..navmesh.triangles.len() {
                if let (Some(corners), Some(floor)) =
                    (navmesh.corners(i), floor_of.get(&(form.as_str(), i as u32)))
                {
                    surfaces.push(crate::handdown::Surface {
                        corners,
                        elevation: elevation_of(*floor),
                    });
                }
            }
        }
    }
    surfaces
}

/// The kinds a player or a script acts on, items apart: one object each.
const USED_KINDS: [&str; 6] = ["DOOR", "CONT", "TERM", "TACT", "ACTI", "FURN"];

/// Leaves each usable object on one elevation. Two islands merged onto two
/// elevations ([`MergedIsland`]) are told apart by their boxes, so what
/// stands in both was built twice: scripts, locks and the placement index
/// know one of the two only, and that could be the one nobody reaches. It
/// stays where its own floor is ([`crate::handdown::home`]); one no floor
/// holds stays as it was. Teleport doors have their elevation already.
fn one_elevation_each(
    mir: &Mir,
    config: &map_slicer::SlicerConfig,
    references: &[mir::Reference],
    surfaces: impl FnOnce() -> Vec<crate::handdown::Surface>,
    runs: &mut [Run],
) -> Vec<String> {
    use crate::handdown::{self, Home};
    let source: BTreeMap<&mir::FormKey, &mir::Reference> = references
        .iter()
        .filter(|r| {
            let kind = r.base_kind.as_deref().unwrap_or("");
            r.teleport.is_none()
                && !r.trigger_volume
                && !r.flags.deleted
                && r.transform.is_finite()
                && (USED_KINDS.contains(&kind) || config.item_kinds.iter().any(|k| k == kind))
        })
        .map(|r| (&r.form, r))
        .collect();
    // The elevations whose cut keeps each.
    let mut kept: BTreeMap<&mir::FormKey, Vec<usize>> = BTreeMap::new();
    for (e, run) in runs.iter().enumerate() {
        let Some(cut) = &run.slicer_config.interior else {
            return Vec::new();
        };
        for q in &run.references {
            let Some((form, r)) = source.get_key_value(&q.form) else {
                continue;
            };
            let shift = q.transform.position[2] - r.transform.position[2];
            if sliced_bounds_z(mir, config, r)
                .is_some_and(|z| !cut_skips(cut, z.map(|v| v + shift)))
            {
                kept.entry(*form).or_default().push(e);
            }
        }
    }
    kept.retain(|_, on| on.len() > 1);
    if kept.is_empty() {
        return Vec::new();
    }
    let surfaces = surfaces();
    let mut stays: BTreeMap<mir::FormKey, usize> = BTreeMap::new();
    let mut named = Vec::new();
    for (form, on) in &kept {
        let r = source[*form];
        let [x, y, origin_z] = r.transform.position;
        let Some(z) = sliced_bounds_z(mir, config, r) else {
            continue;
        };
        // A floor-mounted mesh whose geometry extends both below and above its
        // placement origin (for instance an animated desk with a tunnel shaft
        // hanging into the storey underneath) stands on its origin's floor, not
        // on the storey under its shaft (contracts 14.209).
        let probe_z = if z[0] < origin_z && origin_z < z[1] {
            [origin_z, z[1]]
        } else {
            z
        };
        let found = match handdown::home(&surfaces, [x, y], probe_z) {
            Home::OutOfReach if probe_z != z => handdown::home(&surfaces, [x, y], z),
            other => other,
        };
        if let Home::On { elevation, .. } = found
            && on.contains(&elevation)
        {
            named.push(format!(
                "{form} ({}, elevation {elevation})",
                r.base_kind.as_deref().unwrap_or("")
            ));
            stays.insert((*form).clone(), elevation);
        }
    }
    for (e, run) in runs.iter_mut().enumerate() {
        run.references
            .retain(|r| stays.get(&r.form).is_none_or(|own| *own == e));
    }
    if named.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "{} usable objects stood on more than one elevation; each stays on its own floor's: {}",
        named.len(),
        named.join(", ")
    )]
}

/// The usable objects of an interior that its height cut would leave off
/// every elevation (contracts 14.32, `crate::handdown`): each one that a
/// player or a script would miss, and that belongs to a storey that is
/// built, is handed to the slicer once, on that storey's elevation, at its
/// own height over its own floor and on a hex it may stand on. A teleport
/// door is `doors_onto_floor`'s. An object some elevation places already, one
/// of a storey not built, and one nobody could reach stay as they are; the
/// lines name each object handed over or left off.
fn hand_down_usable(
    mir: &Mir,
    scene: &map::Scene,
    split: &map_builder::storeys::StoreySplit,
    elevation_of: impl Fn(usize) -> Option<usize>,
    runs: &mut [Run],
    frame: &map_builder::walk::Frame,
    door_elevation: &BTreeMap<String, usize>,
) -> Result<Vec<String>, ConvertError> {
    use crate::handdown::{self, Home};
    let config = &scene.slicer_config;
    let interactive = &scene.build_options.interactive;
    let named = handdown_named(mir)?;
    let mut facts = BaseFacts::new(mir)?;
    let at: Vec<BTreeMap<mir::FormKey, usize>> = runs
        .iter()
        .map(|run| {
            run.references
                .iter()
                .enumerate()
                .map(|(i, r)| (r.form.clone(), i))
                .collect()
        })
        .collect();
    // Each elevation's walked ground, its ways and what it places by itself;
    // and what no elevation places.
    let mut grounds: Vec<handdown::Ground> = runs
        .iter()
        .map(|run| {
            let mut walked = vec![false; 40_000];
            for h in run.slicer_config.landmark_walkers.iter().flatten() {
                walked[*h as usize] = true;
            }
            handdown::Ground {
                walked,
                ..handdown::Ground::default()
            }
        })
        .collect();
    let hex_at = |p: [f32; 3]| frame.hex_of_source(f64::from(p[0]), f64::from(p[1]));
    let mut dropped: BTreeMap<String, (&mir::Reference, [f32; 2], bool)> = BTreeMap::new();
    for r in &scene.references {
        let key = r.form.to_string();
        if r.flags.deleted
            || r.flags.initially_disabled
            || r.trigger_volume
            || !r.transform.is_finite()
            || !interactive.contains(&key)
        {
            continue;
        }
        if r.teleport.is_some() {
            if let Some(hex) = hex_at(r.transform.position) {
                let e = door_elevation.get(&key).copied().unwrap_or(0);
                if let Some(ground) = grounds.get_mut(e) {
                    ground.ways.insert(hex);
                }
            }
            continue;
        }
        let kind = r.base_kind.as_deref().unwrap_or("");
        let item = config.item_kinds.iter().any(|k| k == kind);
        let door = config.door_kinds.iter().any(|k| k == kind);
        let known = facts.of(r, &named);
        let missed = handdown::missed(kind, item, known);
        if !missed && !door {
            continue;
        }
        let Some(z) = sliced_bounds_z(mir, config, r) else {
            continue;
        };
        let mut placed = false;
        for (e, run) in runs.iter().enumerate() {
            let Some(cut) = &run.slicer_config.interior else {
                return Ok(Vec::new());
            };
            let Some(q) = at[e].get(&r.form).map(|i| &run.references[*i]) else {
                continue;
            };
            let shift = q.transform.position[2] - r.transform.position[2];
            if !cut_skips(cut, z.map(|v| v + shift)) {
                placed = true;
                if let Some(hex) = hex_at(q.transform.position) {
                    if door {
                        grounds[e].ways.insert(hex);
                    } else {
                        grounds[e].walked[hex as usize] = false;
                    }
                }
            }
        }
        if !placed && missed {
            dropped.insert(key, (r, z, handdown::is_trap(kind, known)));
        }
    }
    if dropped.is_empty() {
        return Ok(Vec::new());
    }
    let surfaces = walked_surfaces(scene, split, &elevation_of);
    for landing in split.connectors.iter().flat_map(|c| &c.landings) {
        if let (Some(e), Some(hex)) = (elevation_of(landing.floor), hex_at(landing.point)) {
            grounds[e].ways.insert(hex);
        }
    }
    let unit = f64::from(scene.window.size) / 200.0;
    let limit = f64::from(handdown::ASIDE) + unit;
    let sight = Sight::new(mir, config, scene.cells.iter().flat_map(|c| &c.references));
    let mut handed: Vec<Vec<String>> = vec![Vec::new(); runs.len()];
    let (mut unbuilt, mut out_of_reach, mut no_hex) = (Vec::new(), Vec::new(), Vec::new());
    for (key, (r, z, trap)) in &dropped {
        let kind = r.base_kind.as_deref().unwrap_or("");
        let [ox, oy, _] = r.transform.position;
        let [x, y] = sliced_footprint(mir, config, r)
            .map_or([ox, oy], |f| handdown::seat([ox, oy], &f.polygon));
        let aside = [x, y] != [ox, oy];
        let inner = config.door_kinds.iter().any(|k| k == kind);
        let home = handdown::home_in_sight(&surfaces, [x, y], *z, |a, b| {
            inner || sight.blocked(&r.form, a, b)
        });
        let (e, floor_z) = match home {
            Home::On { elevation, floor_z } => (elevation, floor_z),
            Home::NotBuilt { floor_z } => {
                unbuilt.push(format!("{key} ({kind}, floor z {floor_z:.0})"));
                continue;
            }
            Home::OutOfReach => {
                out_of_reach.push(format!("{key} ({kind})"));
                continue;
            }
        };
        let Some(own) = hex_at([x, y, 0.0]) else {
            no_hex.push(format!("{key} ({kind}, outside the map)"));
            continue;
        };
        let door = config.door_kinds.iter().any(|k| k == kind);
        let hex = if door {
            // An inner door stands in its doorway or nowhere.
            grounds[e].joins(own).then_some(own)
        } else if *trap {
            // It works where it is: beside its place it is in the way.
            grounds[e].takes(own).then_some(own)
        } else {
            let from = [f64::from(x), f64::from(y)];
            let distance = |h: i32| {
                frame.hex_centre_tile(h).map_or(f64::INFINITY, |c| {
                    let c = frame.source_of_tile(c);
                    (c[0] - from[0]).hypot(c[1] - from[1])
                })
            };
            handdown::stand(own, &grounds[e], distance, limit)
        };
        let Some(hex) = hex else {
            no_hex.push(format!("{key} ({kind}, elevation {e})"));
            continue;
        };
        let cut = runs[e]
            .slicer_config
            .interior
            .as_ref()
            .expect("every run has a cut");
        let up = handdown::rise(cut, *z, floor_z);
        let mut moved = (*r).clone();
        moved.transform.position[2] += cut.floor_z + up - z[0];
        // Moved by whole hexes: things of one shelf keep their places on it.
        if hex != own
            && let (Some(from), Some(to)) = (frame.hex_centre_tile(own), frame.hex_centre_tile(hex))
        {
            let (from, to) = (frame.source_of_tile(from), frame.source_of_tile(to));
            moved.transform.position[0] += (to[0] - from[0]) as f32;
            moved.transform.position[1] += (to[1] - from[1]) as f32;
        }
        if aside {
            let by = [0, 1].map(|k| moved.transform.position[k] - r.transform.position[k]);
            runs[e]
                .slicer_config
                .stands
                .insert(key.clone(), [x + by[0], y + by[1]]);
        }
        hand_over(&mut runs[e].references, moved);
        if !door {
            grounds[e].walked[hex as usize] = false;
            grounds[e].taken.insert(hex);
        }
        handed[e].push(format!(
            "{key} ({kind}, {:+.0} over its floor at z {floor_z:.0}, hex {own}{}{})",
            z[0] - floor_z,
            if hex == own {
                String::new()
            } else {
                format!(" to {hex}")
            },
            if aside {
                ", by its mesh, far from its origin"
            } else {
                ""
            }
        ));
    }
    let mut lines = Vec::new();
    for (e, list) in handed.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
        lines.push(format!(
            "elevation {e}: {} usable objects of the storey stand outside its slice's height \
             band; handed to the slicer over its floor: {}",
            list.len(),
            list.join(", ")
        ));
    }
    for (list, why) in [
        (&unbuilt, "stand on a storey that is not built"),
        (&out_of_reach, "are out of reach of every walked floor"),
        (&no_hex, "have no hex to stand on"),
    ] {
        if !list.is_empty() {
            lines.push(format!(
                "{} usable objects outside every slice's height band {why}, left off: {}",
                list.len(),
                list.join(", ")
            ));
        }
    }
    Ok(lines)
}

/// [`map::settle_hidden`] over the elevations of an interior.
fn settle_hidden(mir: &Mir, given: &[mir::Reference], map: &mut MapRun) {
    let mut runs: Vec<_> = map
        .runs
        .iter_mut()
        .map(|run| (&run.slicer_config, &mut run.references))
        .collect();
    map::settle_hidden(
        given,
        &mut map.groups,
        &mut map.build_options.hidden,
        &mut map.references,
        &mut runs,
        map.projection.tile_units(),
        |config, r| {
            let mut mesh = mir.mesh(r.mesh.as_deref()?).ok()?;
            Some(config.mesh_facts(&mut mesh))
        },
    );
}

/// Puts a moved reference in place of its own copy among an elevation's
/// references, or adds it (an island's pruning took it out). The other
/// elevations keep their copies, which their cuts skip.
fn hand_over(references: &mut Vec<mir::Reference>, moved: mir::Reference) {
    match references.iter_mut().find(|r| r.form == moved.form) {
        Some(r) => *r = moved,
        None => references.push(moved),
    }
}

/// What `crate::handdown` asks of a base object, read once.
struct BaseFacts {
    records: mir::Records,
    bases: BTreeMap<String, crate::handdown::Facts>,
}

impl BaseFacts {
    fn new(mir: &Mir) -> Result<Self, ConvertError> {
        Ok(Self {
            records: mir.records().map_err(stage)?,
            bases: BTreeMap::new(),
        })
    }

    /// The facts of a reference; `named`: [`handdown_named`].
    fn of(&mut self, r: &mir::Reference, named: &BTreeSet<mir::FormKey>) -> crate::handdown::Facts {
        use crate::handdown;
        let records = &self.records;
        let base = *self.bases.entry(r.base.to_string()).or_insert_with(|| {
            let script = records
                .base_object(&r.base)
                .ok()
                .flatten()
                .and_then(|o| o.script);
            let source = script
                .as_ref()
                .and_then(|s| records.script_source(s).ok().flatten());
            let source = source.as_deref();
            handdown::Facts {
                script: script.is_some(),
                used: source.is_some_and(handdown::runs_when_used),
                touched: source.is_some_and(handdown::runs_when_touched),
                water: crate::backdrop_stage::is_water_activator(
                    records,
                    r.base_kind.as_deref(),
                    &r.base,
                ),
                items: records
                    .inventory(&r.base)
                    .is_ok_and(|items| !items.is_empty()),
                ..handdown::Facts::default()
            }
        });
        handdown::Facts {
            named: named.contains(&r.form),
            lock: r.lock.is_some(),
            ..base
        }
    }
}

/// The placed references a player or a script would look for by name: quest
/// targets, what a script, a condition or a package names, and what activates
/// another reference (its activation parent).
fn handdown_named(mir: &Mir) -> Result<std::sync::Arc<BTreeSet<mir::FormKey>>, ConvertError> {
    crate::cache::records_memo(mir, "handdown_named", |records| {
        Ok(records
            .ref_referrals()?
            .into_iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    mir::RefReason::QuestTarget
                        | mir::RefReason::Script
                        | mir::RefReason::Condition
                        | mir::RefReason::ConditionParam
                        | mir::RefReason::PackageTarget
                        | mir::RefReason::PackageLocation
                        // A switch without a script: what it opens is lost
                        // with it (14.39).
                        | mir::RefReason::ActivateParent
                )
            })
            .map(|r| r.reference)
            .collect())
    })
    .map_err(stage)
}

/// The bounds of a mesh as the slicer measures it, by its hash and the
/// slicer's three mesh filters.
type MeshBounds = BTreeMap<(String, bool, bool, bool), Option<[[f32; 3]; 2]>>;

/// The lowest and highest point of a reference's mesh as the slicer places
/// it (`SlicerConfig::mesh_facts`); `None` without a converted mesh or its
/// geometry. A mesh is read once per process: its hash is its content.
fn sliced_bounds_z(
    mir: &Mir,
    config: &map_slicer::SlicerConfig,
    r: &mir::Reference,
) -> Option<[f32; 2]> {
    sliced_footprint(mir, config, r).map(|f| f.z)
}

/// The outline and heights of a reference's mesh, as [`sliced_bounds_z`].
fn sliced_footprint(
    mir: &Mir,
    config: &map_slicer::SlicerConfig,
    r: &mir::Reference,
) -> Option<map_slicer::Footprint> {
    static SEEN: std::sync::Mutex<MeshBounds> = std::sync::Mutex::new(BTreeMap::new());
    let hash = r.mesh.as_deref()?;
    let key = (
        hash.to_owned(),
        config.skip_blend_shapes,
        config.skip_flat_fills,
        config.skip_helper_shapes,
    );
    let mut seen = SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let bounds = (*seen.entry(key).or_insert_with(|| {
        let mut mesh = mir.mesh(hash).ok()?;
        config.mesh_facts(&mut mesh).bounds
    }))?;
    Some(map_slicer::Footprint::of(&r.transform, bounds))
}

/// The base kinds whose meshes stand in the way of a look.
const SOLID_KINDS: [&str; 3] = ["STAT", "SCOL", "DOOR"];

/// What stands between two points of an interior, by its meshes
/// (`crate::handdown::home_in_sight`).
struct Sight<'a> {
    mir: &'a Mir,
    config: &'a map_slicer::SlicerConfig,
    solid: Vec<&'a mir::Reference>,
    triangles: std::cell::RefCell<BTreeMap<String, Vec<[[f32; 3]; 3]>>>,
}

impl<'a> Sight<'a> {
    fn new(
        mir: &'a Mir,
        config: &'a map_slicer::SlicerConfig,
        references: impl Iterator<Item = &'a mir::Reference>,
    ) -> Self {
        let solid = references
            .filter(|r| {
                r.mesh.is_some()
                    && !r.flags.deleted
                    && !r.flags.initially_disabled
                    && r.transform.is_finite()
                    && r.base_kind
                        .as_deref()
                        .is_some_and(|k| SOLID_KINDS.contains(&k))
            })
            .collect();
        Self {
            mir,
            config,
            solid,
            triangles: std::cell::RefCell::default(),
        }
    }

    /// Whether something solid other than `own` is between `a` and `b`.
    fn blocked(&self, own: &mir::FormKey, a: [f32; 3], b: [f32; 3]) -> bool {
        let lo = [0, 1, 2].map(|i| a[i].min(b[i]));
        let hi = [0, 1, 2].map(|i| a[i].max(b[i]));
        self.solid.iter().any(|r| {
            let Some([z0, z1]) = sliced_bounds_z(self.mir, self.config, r) else {
                return false;
            };
            if &r.form == own || z1 < lo[2] || z0 > hi[2] {
                return false;
            }
            let hash = r.mesh.clone().unwrap_or_default();
            let mut cache = self.triangles.borrow_mut();
            let triangles = cache.entry(hash).or_insert_with_key(|hash| {
                let Ok(mut mesh) = self.mir.mesh(hash) else {
                    return Vec::new();
                };
                // The slicer's filters: glows and flat fills are no walls.
                self.config.mesh_facts(&mut mesh);
                mesh.primitives
                    .iter()
                    .flat_map(|p| {
                        p.indices.as_chunks::<3>().0.iter().filter_map(|t| {
                            let at = |i: u32| p.positions.get(i as usize).copied();
                            Some([at(t[0])?, at(t[1])?, at(t[2])?])
                        })
                    })
                    .collect()
            });
            let m = r.transform.matrix();
            let place = |p: [f32; 3]| {
                [0, 1, 2].map(|i| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3])
            };
            triangles.iter().any(|t| {
                let t = t.map(place);
                (0..3).all(|i| t.iter().any(|c| c[i] >= lo[i]) && t.iter().any(|c| c[i] <= hi[i]))
                    && crate::handdown::crosses(a, b, &t)
            })
        })
    }
}

/// Whether the interior height cut skips a reference whose placed bounds
/// span `z` (source heights): the slicer's rule (`map_slicer`, interior
/// slicing) of a reference wholly above the cut, hanging from it, or wholly
/// below the floor band.
fn cut_skips(cut: &map_slicer::InteriorSlice, z: [f32; 2]) -> bool {
    let [lo, hi] = z.map(|v| v - cut.floor_z);
    lo >= cut.cut_height
        || hi < cut.floor_band[0]
        || (hi > cut.cut_height && lo > cut.hang_clearance)
}

/// The lowest and highest point of a reference's mesh as placed; `None`
/// without a converted mesh or its geometry.
fn placed_bounds_z(mir: &Mir, r: &mir::Reference) -> Option<[f32; 2]> {
    let mesh = mir.mesh(r.mesh.as_deref()?).ok()?;
    let bounds = map_slicer::MeshFacts::of(&mesh).bounds?;
    Some(map_slicer::Footprint::of(&r.transform, bounds).z)
}

/// How far above a floor a door's origin may stand and still be that
/// floor's door (`world_storeys`): a door's origin may be the middle of
/// its frame.
const DOOR_ABOVE: f32 = 256.0;
/// How far below a floor a door's origin may stand and still be that
/// floor's door (`world_storeys`).
const DOOR_BELOW: f32 = 64.0;

/// A storey smaller than this many hexes (of the map's window: its side
/// over 200) is a landing: a stair head or a door's step, not a floor of
/// its own ([`world_storeys`]).
pub const LANDING_HEXES: f32 = 24.0;

/// Minimum XY clearance (in hexes) required before a left-out storey island
/// may merge onto a kept elevation ([`world_storeys`], Wave N+6).
pub const DISJOINT_MARGIN_HEXES: f32 = 2.0;

/// One left-out navmesh floor island merged onto a kept elevation because its
/// XY box (+ [`DISJOINT_MARGIN_HEXES`]) overlaps nothing on that elevation.
#[derive(Debug, Clone, PartialEq)]
struct MergedIsland {
    storey: usize,
    floor: usize,
    elevation: usize,
    min: [f32; 2],
    max: [f32; 2],
    floor_z: f32,
    area: f32,
    /// Ownership box padded by 1 hex (guaranteed mutually disjoint on its
    /// elevation because every pair of boxes keeps >= 2 hexes of clearance).
    own_min: [f32; 2],
    own_max: [f32; 2],
}

impl MergedIsland {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.own_min[0] && x <= self.own_max[0] && y >= self.own_min[1] && y <= self.own_max[1]
    }
}

/// Whether two axis-aligned XY boxes overlap once expanded by `margin`.
fn boxes_overlap_with_margin(
    a_min: [f32; 2],
    a_max: [f32; 2],
    b_min: [f32; 2],
    b_max: [f32; 2],
    margin: f32,
) -> bool {
    a_min[0] - margin <= b_max[0]
        && b_min[0] <= a_max[0] + margin
        && a_min[1] - margin <= b_max[1]
        && b_min[1] <= a_max[1] + margin
}

/// What [`world_storeys`] decided.
#[derive(Debug, Clone, PartialEq, Default)]
struct WorldStoreys {
    /// The storeys kept, as elevations 0, 1, 2 (indices into the storeys
    /// after the landings joined).
    chosen: Vec<usize>,
    /// Left-out navmesh floor islands merged onto a kept elevation.
    merged: Vec<MergedIsland>,
    /// Each teleport door's storey (form key to storey index).
    door_storeys: BTreeMap<String, usize>,
    /// Each teleport door's target elevation (when its storey is kept or its
    /// floor island merged onto a kept elevation).
    door_elevations: BTreeMap<String, usize>,
    /// The navmesh floor each teleport door stands on.
    door_floors: BTreeMap<String, usize>,
    lines: Vec<String>,
}

impl WorldStoreys {
    /// Elevation holding `floor` (either a primary chosen storey or a merged
    /// disjoint island).
    fn elevation_of_floor(&self, storeys: &[Storey], floor: usize) -> Option<usize> {
        if let Some(s) = storey_of(storeys, floor)
            && let Some(e) = self.chosen.iter().position(|c| *c == s)
        {
            return Some(e);
        }
        self.merged
            .iter()
            .find(|m| m.floor == floor)
            .map(|m| m.elevation)
    }
}

/// The landing rule of [`world_storeys`]: each storey under `landing_area`
/// joins the largest storey a connector leads to from it, the smallest first.
fn join_landings(
    split: &map_builder::storeys::StoreySplit,
    storeys: &mut Vec<Storey>,
    landing_area: f32,
    lines: &mut Vec<String>,
) {
    // Storeys a connector joins, by storey index pair.
    let joined = |storeys: &[Storey]| -> BTreeSet<(usize, usize)> {
        let mut out = BTreeSet::new();
        for c in &split.connectors {
            let ends: BTreeSet<usize> = c
                .landings
                .iter()
                .filter_map(|l| storey_of(storeys, l.floor))
                .collect();
            for a in &ends {
                for b in &ends {
                    if a != b {
                        out.insert((*a, *b));
                    }
                }
            }
        }
        out
    };
    loop {
        let pairs = joined(storeys);
        // The smallest landing with a neighbour, into its largest neighbour.
        let mut best: Option<(usize, usize)> = None;
        for (s, storey) in storeys.iter().enumerate() {
            if storey.area >= landing_area {
                continue;
            }
            let Some(into) = pairs
                .iter()
                .filter(|(a, _)| *a == s)
                .map(|(_, b)| *b)
                .max_by(|a, b| storeys[*a].area.total_cmp(&storeys[*b].area).then(b.cmp(a)))
            else {
                continue;
            };
            if best.is_none_or(|(bs, _)| storey.area < storeys[bs].area) {
                best = Some((s, into));
            }
        }
        let Some((s, into)) = best else { break };
        let landing = storeys.remove(s);
        let into = if into > s { into - 1 } else { into };
        lines.push(format!(
            "landing joined: the storey at z {:.1} ({:.0} square units, under {LANDING_HEXES} \
             hexes) is walked with the storey at z {:.1}",
            landing.floor_z, landing.area, storeys[into].floor_z
        ));
        storeys[into].area += landing.area;
        storeys[into].floors.extend(landing.floors);
        storeys[into].floors.sort_unstable();
    }
}

/// The landing rule for what is left of a storey once its other floors were
/// merged onto kept elevations ([`choose_storeys`]): a rest of less than
/// `landing_area` is no storey of its own, and each of its floors joins the
/// largest kept storey a connector leads to from it. A floor no connector
/// joins to a kept elevation stays left out.
fn join_rests(
    split: &map_builder::storeys::StoreySplit,
    storeys: &mut [Storey],
    chosen: &[usize],
    merged: &[MergedIsland],
    landing_area: f32,
    lines: &mut Vec<String>,
) {
    let elevation_of = |storeys: &[Storey], floor: usize| {
        storey_of(storeys, floor)
            .and_then(|s| chosen.iter().position(|c| *c == s))
            .or_else(|| {
                merged
                    .iter()
                    .find(|m| m.floor == floor)
                    .map(|m| m.elevation)
            })
    };
    let area = |floors: &[usize]| floors.iter().map(|f| split.floors[*f].area).sum::<f32>();
    for s in (0..storeys.len()).filter(|s| !chosen.contains(s)) {
        let rest: Vec<usize> = storeys[s]
            .floors
            .iter()
            .copied()
            .filter(|f| merged.iter().all(|m| m.floor != *f))
            .collect();
        if area(&rest) >= landing_area {
            continue;
        }
        for f in rest {
            let Some(into) = split
                .connectors
                .iter()
                .filter(|c| c.landings.iter().any(|l| l.floor == f))
                .flat_map(|c| &c.landings)
                .filter_map(|l| Some(chosen[elevation_of(storeys, l.floor)?]))
                .max_by(|a, b| storeys[*a].area.total_cmp(&storeys[*b].area).then(b.cmp(a)))
            else {
                continue;
            };
            let floor = &split.floors[f];
            lines.push(format!(
                "landing joined: the floor at z {:.1} ({:.0} square units), left of a storey \
                 merged onto others, is walked with the storey at z {:.1}",
                floor.floor_z, floor.area, storeys[into].floor_z
            ));
            storeys[s].floors.retain(|g| *g != f);
            storeys[s].area -= floor.area;
            storeys[into].area += floor.area;
            storeys[into].floors.push(f);
            storeys[into].floors.sort_unstable();
        }
    }
}

/// The whole-world storey rule (contracts 14.4, "Generated maps"), over the
/// storeys [`group_floors`] made:
///
/// - **Landings.** A storey of less than [`LANDING_HEXES`] hexes joins the
///   storey a connector leads to from it (the largest such), repeatedly: a
///   stair head or a door's step is walked as part of the floor it serves
///   (a storey walks its floors' triangles at any height), never an
///   elevation of its own whose few hexes the door's grids take.
/// - **Doors first.** Each teleport door (`doors`: form key and position)
///   belongs to the storey holding its floor: among the floors from
///   [`DOOR_BELOW`] above its origin to [`DOOR_ABOVE`] below it (a door's
///   origin may stand at the middle of its frame), the one whose plan box
///   lies nearest the door, then the nearest in height; with none in that
///   band, the floor nearest its height. At most three storeys are kept, those
///   holding a door before those without (a door on a storey left out
///   would leave its link one way), then the largest, in height order.
fn world_storeys(
    split: &map_builder::storeys::StoreySplit,
    storeys: &mut Vec<Storey>,
    doors: &[(String, [f32; 3])],
    window_side: f32,
) -> WorldStoreys {
    let mut lines = Vec::new();
    let hex = window_side / 200.0;
    let landing_area = LANDING_HEXES * hex * hex;
    join_landings(split, storeys, landing_area, &mut lines);
    // Each door's storey and specific navmesh floor (doc above).
    let mut door_storeys = BTreeMap::new();
    let mut door_floors: BTreeMap<String, usize> = BTreeMap::new();
    for (form, [x, y, z]) in doors {
        let best = storeys
            .iter()
            .enumerate()
            .flat_map(|(s, storey)| {
                storey.floors.iter().map(move |&f| {
                    let floor = &split.floors[f];
                    let dz = z - floor.floor_z;
                    let banded = (-DOOR_BELOW..=DOOR_ABOVE).contains(&dz);
                    let dx = (floor.min[0] - x).max(x - floor.max[0]).max(0.0);
                    let dy = (floor.min[1] - y).max(y - floor.max[1]).max(0.0);
                    let plan = if banded { dx.hypot(dy) } else { 0.0 };
                    (s, f, u8::from(!banded), plan, dz.abs())
                })
            })
            .min_by(|a, b| {
                a.2.cmp(&b.2)
                    .then(a.3.total_cmp(&b.3))
                    .then(a.4.total_cmp(&b.4))
                    .then(a.0.cmp(&b.0))
                    .then(a.1.cmp(&b.1))
            });
        if let Some((s, f, ..)) = best {
            door_storeys.insert(form.clone(), s);
            door_floors.insert(form.clone(), f);
        }
    }
    let with_door: BTreeSet<usize> = door_storeys.values().copied().collect();
    let door_floor_set: BTreeSet<usize> = door_floors.values().copied().collect();
    let (chosen, merged) =
        choose_storeys(split, storeys, &with_door, &door_floor_set, hex, &mut lines);
    join_rests(split, storeys, &chosen, &merged, landing_area, &mut lines);
    for (form, f) in &door_floors {
        if let Some(s) = storey_of(storeys, *f) {
            door_storeys.insert(form.clone(), s);
        }
    }

    let mut door_elevations: BTreeMap<String, usize> = BTreeMap::new();
    for (form, &s) in &door_storeys {
        if let Some(e) = chosen.iter().position(|c| *c == s) {
            door_elevations.insert(form.clone(), e);
        } else if let Some(&f) = door_floors.get(form)
            && let Some(m) = merged.iter().find(|m| m.floor == f)
        {
            door_elevations.insert(form.clone(), m.elevation);
        }
    }
    let doors_left_out: Vec<&String> = door_storeys
        .keys()
        .filter(|d| !door_elevations.contains_key(*d))
        .collect();
    if !with_door.is_empty() {
        lines.push(format!(
            "storeys holding doors kept first: {} of {} storeys hold a teleport door{}",
            with_door.len(),
            storeys.len(),
            if doors_left_out.is_empty() {
                String::new()
            } else {
                format!(
                    "; more than three do, so doors {} stand on the nearest kept storey",
                    doors_left_out
                        .iter()
                        .map(|d| d.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ));
    }
    WorldStoreys {
        chosen,
        merged,
        door_storeys,
        door_elevations,
        door_floors,
        lines,
    }
}

/// The storeys one map keeps of `storeys`, as elevations 0, 1, 2, and the
/// floors of the others it takes too: at most three, those holding a door
/// (`with_door`) first, then the largest; a floor left out goes onto a kept
/// elevation it lies clear of.
fn choose_storeys(
    split: &map_builder::storeys::StoreySplit,
    storeys: &[Storey],
    with_door: &BTreeSet<usize>,
    door_floor_set: &BTreeSet<usize>,
    hex: f32,
    lines: &mut Vec<String>,
) -> (Vec<usize>, Vec<MergedIsland>) {
    let mut order: Vec<usize> = (0..storeys.len()).collect();
    order.sort_by(|a, b| {
        with_door
            .contains(b)
            .cmp(&with_door.contains(a))
            .then(storeys[*b].area.total_cmp(&storeys[*a].area))
            .then(a.cmp(b))
    });
    let mut chosen: Vec<usize> = order.into_iter().take(3).collect();
    chosen.sort_unstable();

    // Disjoint-XY island merge (Wave N+6): when more than 3 storeys exist,
    // test each left-out navmesh floor island against the kept elevations. An
    // island merges onto the elevation already holding a sibling floor of its
    // own storey (when any) else the nearest-height kept elevation whose
    // existing XY boxes from other storeys all clear it by at least
    // `DISJOINT_MARGIN_HEXES` hexes. Co-planar floors of the same storey sit
    // at the same height and do not block one another in XY.
    let mut merged: Vec<MergedIsland> = Vec::new();
    if storeys.len() > chosen.len() && !chosen.is_empty() {
        type ElevationBox = (usize, [f32; 2], [f32; 2]);
        let margin = DISJOINT_MARGIN_HEXES * hex;
        let mut boxes_on: Vec<Vec<ElevationBox>> = chosen
            .iter()
            .map(|&s| {
                storeys[s]
                    .floors
                    .iter()
                    .map(|&f| (s, split.floors[f].min, split.floors[f].max))
                    .collect()
            })
            .collect();
        let mut candidates: Vec<(usize, usize)> = Vec::new();
        for (s, storey) in storeys.iter().enumerate() {
            if chosen.contains(&s) {
                continue;
            }
            for &f in &storey.floors {
                candidates.push((s, f));
            }
        }
        candidates.sort_by(|&(sa, fa), &(sb, fb)| {
            door_floor_set
                .contains(&fb)
                .cmp(&door_floor_set.contains(&fa))
                .then_with(|| split.floors[fb].area.total_cmp(&split.floors[fa].area))
                .then_with(|| fa.cmp(&fb))
                .then_with(|| sa.cmp(&sb))
        });
        for (s, f) in candidates {
            let floor = &split.floors[f];
            let mut elev_order: Vec<usize> = (0..chosen.len()).collect();
            elev_order.sort_by(|&ea, &eb| {
                let same_a = !boxes_on[ea].iter().any(|(bs, _, _)| *bs == s);
                let same_b = !boxes_on[eb].iter().any(|(bs, _, _)| *bs == s);
                let da = (storeys[chosen[ea]].floor_z - floor.floor_z).abs();
                let db = (storeys[chosen[eb]].floor_z - floor.floor_z).abs();
                same_a
                    .cmp(&same_b)
                    .then_with(|| da.total_cmp(&db))
                    .then_with(|| ea.cmp(&eb))
            });
            let target = elev_order.into_iter().find(|&e| {
                !boxes_on[e].iter().any(|&(bs, b_min, b_max)| {
                    bs != s && boxes_overlap_with_margin(floor.min, floor.max, b_min, b_max, margin)
                })
            });
            if let Some(e) = target {
                boxes_on[e].push((s, floor.min, floor.max));
                let pad = hex;
                merged.push(MergedIsland {
                    storey: s,
                    floor: f,
                    elevation: e,
                    min: floor.min,
                    max: floor.max,
                    floor_z: floor.floor_z,
                    area: floor.area,
                    own_min: [floor.min[0] - pad, floor.min[1] - pad],
                    own_max: [floor.max[0] + pad, floor.max[1] + pad],
                });
                lines.push(format!(
                    "disjoint island merged: floor z {:.1} ({:.0} square units, storey {s}) onto \
                     elevation {e} (z {:.1}); at least {DISJOINT_MARGIN_HEXES} hexes clear in XY",
                    floor.floor_z, floor.area, storeys[chosen[e]].floor_z
                ));
            } else {
                lines.push(format!(
                    "disjoint island left out: floor z {:.1} ({:.0} square units, storey {s}) \
                     overlaps every kept elevation within {DISJOINT_MARGIN_HEXES} hexes in XY",
                    floor.floor_z, floor.area
                ));
            }
        }
    }
    (chosen, merged)
}

/// Plans every map of the layer, in order.
fn plan(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    hub: Option<&hub::HubOptions>,
    world_plan: Option<&str>,
) -> Result<Plan, ConvertError> {
    let mut taken_stems: BTreeSet<String> = maps.iter().map(|m| m.slice.map_stem()).collect();
    for map in maps {
        for d in map.slice.districts.iter().flatten() {
            taken_stems.insert(d.map.clone());
        }
    }
    let extra_map_budget = match world_plan {
        Some(text) => {
            let first_map = serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .and_then(|v| v.get("limits")?.get("first_map")?.as_u64())
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(151);
            let max_maps =
                (crate::world::partition::MAX_MAP as usize + 1).saturating_sub(first_map);
            max_maps.saturating_sub(maps.len())
        }
        None => usize::MAX,
    };
    let mut plan = Plan {
        maps: Vec::new(),
        stairs: Vec::new(),
        hubs: Vec::new(),
        world: world_plan.is_some(),
        taken_stems,
        extra_map_budget,
        further: Vec::new(),
    };
    {
        let _t = crate::timings::span("plan the maps");
        if let Some(options) = hub {
            // A town-map hub (contracts 12.6): the start exterior's pockets
            // first, then the layer's other maps.
            hub::plan_maps(inputs, mir, maps, options, &mut plan)?;
        } else if let Some(world_text) = world_plan
            && maps.iter().any(|m| m.hub)
        {
            hub::plan_world_maps(inputs, mir, maps, world_text, &mut plan)?;
        } else {
            let all: Vec<usize> = (0..maps.len()).collect();
            plan_selected_maps(inputs, mir, maps, &all, &mut plan)?;
        }
    }
    {
        let _t = crate::timings::span("plan the further storeys");
        further::plan_queued(mir, &mut plan)?;
    }
    let has_hubs = !plan.hubs.is_empty();
    {
        let _t = crate::timings::span("backdrop and routes");
        apply_backdrop(&mut plan, mir, inputs.sim_on())?;
        apply_routes(&mut plan, mir)?;
        // A hub interior's storeys nothing arrives on go, then the routes
        // are planned again over what is left.
        if has_hubs && hub::drop_all_dead_storeys(&mut plan) {
            apply_routes(&mut plan, mir)?;
        }
        apply_floorplate(&mut plan);
        if has_hubs {
            hub::configure(&mut plan)?;
        }
    }
    {
        let _t = crate::timings::span("dressing");
        apply_dressing(&mut plan, mir)?;
    }
    if has_hubs {
        let _t = crate::timings::span("overhead, rigid and arrival cutaways");
        apply_overhead(&mut plan, mir)?;
        apply_rigid(&mut plan, mir)?;
        hub::arrival_cutaways(&mut plan, mir)?;
    }
    Ok(plan)
}

/// Overhead pieces of every hub pocket run (`crate::overhead`, contracts
/// 12.6, "Whole buildings"): a piece standing over the pocket's walk goes
/// whole, with what only holds it up or hangs from it; a structure holding
/// a way out of the town (a portal door) stays whole. Heights are measured
/// from the run's own walkable surface. `map-report.md` gets the counts.
fn apply_overhead(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    let per_hub_portals: Vec<Vec<[f32; 3]>> = plan
        .hubs
        .iter()
        .map(|h| h.plan.portals.iter().map(|p| p.position).collect())
        .collect();
    let mut boxes: BTreeMap<String, Option<[[f32; 3]; 2]>> = BTreeMap::new();
    for map in plan.maps.iter_mut() {
        let Some(hub_index) = map
            .hub
            .as_ref()
            .filter(|h| h.level.is_some())
            .map(|h| h.hub_index)
        else {
            continue;
        };
        let portals = per_hub_portals
            .get(hub_index)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(cut) = map
            .backdrop
            .as_ref()
            .and_then(|b| b.ceiling_cut_z)
            .map(|z| z as f32)
        else {
            continue;
        };
        let frame = map_builder::walk::Frame::new(&map.window, &map.projection).map_err(stage)?;
        let keep: BTreeSet<String> = map
            .build_options
            .interactive
            .iter()
            .chain(map.build_options.hidden.iter())
            .cloned()
            .collect();
        let MapRun {
            runs,
            sampler,
            split_lines,
            cells,
            ..
        } = map;
        let cells: &[CellDoc] = cells;
        for run in runs.iter_mut() {
            let walk: BTreeSet<i32> = run
                .slicer_config
                .landmark_walkers
                .iter()
                .flatten()
                .copied()
                .filter(|h| map_builder::inside_view_border(*h))
                .collect();
            let triangles = run_triangles(run, cells);
            if walk.is_empty() || triangles.is_empty() {
                continue;
            }
            let reference = match run.terrain {
                Terrain::Land => {
                    crate::backdrop_stage::floor_reference(&triangles, None, Some(&*sampler))
                }
                Terrain::Blank(z) => {
                    crate::backdrop_stage::floor_reference(&triangles, Some(z), None)
                }
            };
            struct Walk<'a> {
                frame: &'a map_builder::walk::Frame,
                walk: &'a BTreeSet<i32>,
                reference: &'a map_slicer::FloorReference,
            }
            impl crate::overhead::Ground for Walk<'_> {
                fn walk(&self, x: f32, y: f32) -> Option<f32> {
                    (self
                        .frame
                        .hex_of_source(f64::from(x), f64::from(y))
                        .is_some_and(|h| self.walk.contains(&h))
                        && self.reference.on_mesh_near(x, y))
                    .then(|| self.reference.height(x, y))
                }
                fn floor(&self, x: f32, y: f32) -> f32 {
                    self.reference.height(x, y)
                }
            }
            let ground = Walk {
                frame: &frame,
                walk: &walk,
                reference: &reference,
            };
            let mut pieces = Vec::new();
            for r in &run.references {
                let Some(hash) = r.mesh.as_ref() else {
                    continue;
                };
                let local = *boxes
                    .entry(hash.clone())
                    .or_insert_with(|| mir.mesh(hash).ok().and_then(|m| mesh_box(&m)));
                let Some(local) = local else { continue };
                let b = placed_box(local, &r.transform.matrix());
                let key = r.form.to_string();
                let plan_box = [b[0][0], b[0][1], b[1][0], b[1][1]];
                let whole = portals
                    .iter()
                    .any(|p| !hub::holders(&[(plan_box, b[1][2] - b[0][2], 0)], *p).is_empty());
                pieces.push(crate::overhead::Piece {
                    removable: !keep.contains(&key)
                        && matches!(r.base_kind.as_deref(), Some("STAT" | "SCOL" | "MSTT")),
                    key,
                    bounds: b,
                    whole,
                });
            }
            let decision = crate::overhead::decide(&pieces, &ground, cut);
            let out = decision.removed();
            if !out.is_empty() || !decision.kept_whole.is_empty() {
                run.references
                    .retain(|r| !out.contains(&r.form.to_string()));
                split_lines.push(format!(
                    "overhead: {} pieces standing over the walk of {} left out whole, with {} \
                     pieces that only held them up or hung from them and {} poles left carrying \
                     nothing; {} structures holding a way out kept whole",
                    decision.overhead.len(),
                    run.label,
                    decision.assembly.len(),
                    decision.poles.len(),
                    decision.kept_whole.len()
                ));
            }
        }
    }
    Ok(())
}

/// Upright structures keep their shape on every flattened hub pocket run
/// (`crate::overhead::carries_walk`, contracts 12.6, "Whole buildings"): a
/// piece that carries none of the run's walk is lowered as one piece
/// (`map_slicer::BackdropConfig::rigid`); ground pieces, decks and ramps
/// are flattened vertex by vertex as before.
fn apply_rigid(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    let mut meshes: BTreeMap<String, Option<Vec<[[f32; 3]; 3]>>> = BTreeMap::new();
    for map in plan.maps.iter_mut() {
        if !map.hub.as_ref().is_some_and(|h| h.level.is_some()) {
            continue;
        }
        let MapRun {
            runs,
            cells,
            split_lines,
            ..
        } = map;
        let cells: &[CellDoc] = cells;
        for run in runs.iter_mut() {
            let flat = run
                .slicer_config
                .backdrop
                .as_ref()
                .is_some_and(|b| matches!(b.floor_mode, map_slicer::FloorMode::NavmeshFlat(_)));
            if !flat {
                continue;
            }
            // The run's walkable navmesh vertices, by 64-unit cell.
            let mut walk: BTreeMap<(i32, i32), Vec<[f32; 3]>> = BTreeMap::new();
            for t in run_triangles(run, cells) {
                for v in t {
                    walk.entry(((v[0] / 64.0).floor() as i32, (v[1] / 64.0).floor() as i32))
                        .or_default()
                        .push(v);
                }
            }
            let mut rigid = BTreeSet::new();
            let mut walk_pieces = 0usize;
            for r in &run.references {
                let Some(hash) = r.mesh.as_ref() else {
                    continue;
                };
                let local = meshes.entry(hash.clone()).or_insert_with(|| {
                    mir.mesh(hash).ok().map(|m| {
                        m.primitives
                            .iter()
                            .flat_map(|p| {
                                p.indices.as_chunks::<3>().0.iter().filter_map(|t| {
                                    let at = |i: u32| p.positions.get(i as usize).copied();
                                    Some([at(t[0])?, at(t[1])?, at(t[2])?])
                                })
                            })
                            .collect()
                    })
                });
                let Some(local) = local.as_ref() else {
                    continue;
                };
                let m = r.transform.matrix();
                let place = |v: [f32; 3]| {
                    [0, 1, 2].map(|k| m[k][0] * v[0] + m[k][1] * v[1] + m[k][2] * v[2] + m[k][3])
                };
                let placed: Vec<[[f32; 3]; 3]> = local
                    .iter()
                    .map(|t| [place(t[0]), place(t[1]), place(t[2])])
                    .collect();
                let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
                for v in placed.iter().flatten() {
                    for k in 0..3 {
                        b[0][k] = b[0][k].min(v[k]);
                        b[1][k] = b[1][k].max(v[k]);
                    }
                }
                if !b[0][0].is_finite() {
                    continue;
                }
                let t = crate::overhead::WALK_ON_UNITS;
                let mut inside = Vec::new();
                for x in
                    ((b[0][0] - t) / 64.0).floor() as i32..=((b[1][0] + t) / 64.0).floor() as i32
                {
                    for y in ((b[0][1] - t) / 64.0).floor() as i32
                        ..=((b[1][1] + t) / 64.0).floor() as i32
                    {
                        if let Some(vs) = walk.get(&(x, y)) {
                            inside.extend(vs.iter().filter(|v| {
                                (0..3).all(|k| v[k] >= b[0][k] - t && v[k] <= b[1][k] + t)
                            }));
                        }
                    }
                }
                if crate::overhead::carries_walk(&placed, &inside) {
                    walk_pieces += 1;
                } else {
                    rigid.insert(r.form.to_string());
                }
            }
            split_lines.push(format!(
                "flattened floors of {}: {walk_pieces} walk pieces flattened vertex by vertex, {} \
                 upright pieces lowered as one piece (their true shape kept)",
                run.label,
                rigid.len()
            ));
            if let Some(config) = run.slicer_config.backdrop.as_mut() {
                config.rigid = rigid;
            }
        }
    }
    Ok(())
}

/// Slope dressing (`crate::dressing`, contracts 12.6) on every painted map
/// whose floors are flattened (`floor_mode = "navmesh_flat"`), its runs and
/// a hub pocket's context run: the small statics on a slope that nothing
/// scripted touches are left out of the run's references (never painted);
/// `map-report.md` gets the counts per elevation.
fn apply_dressing(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    // Exteriors only: a slope is the terrain's (an interior has none; its
    // tilted props are no slope dressing).
    let flat = |m: &MapRun| {
        m.interior.is_none()
            && m.backdrop
                .as_ref()
                .is_some_and(|b| b.floor_mode == crate::target_b::FloorMode::NavmeshFlat)
    };
    if !plan.maps.iter().any(flat) {
        return Ok(());
    }
    // The anchors: what a quest or a script names, and every scripted or
    // usable activator, furniture or terminal the map keeps interactive.
    let anchors: BTreeSet<String> = crate::backdrop_stage::activation_named(mir)
        .iter()
        .map(ToString::to_string)
        .collect();
    let below_picture: Vec<bool> = plan
        .hubs
        .iter()
        .map(|h| h.options.below_deck == hub::BelowDeck::Picture)
        .collect();
    let mut boxes: BTreeMap<String, Option<[[f32; 3]; 2]>> = BTreeMap::new();
    for map in plan.maps.iter_mut().filter(|m| flat(m)) {
        let picture = map
            .hub
            .as_ref()
            .and_then(|h| below_picture.get(h.hub_index).copied())
            .unwrap_or(false);
        let mut own = anchors.clone();
        own.extend(
            map.references
                .iter()
                .filter(|r| {
                    matches!(
                        r.base_kind.as_deref(),
                        Some("ACTI" | "TACT" | "FURN" | "TERM")
                    )
                })
                .map(|r| r.form.to_string())
                .filter(|k| map.build_options.interactive.contains(k)),
        );
        // Hidden references (an enable group's children) are never dressing.
        let hidden = map.build_options.hidden.clone();
        let MapRun {
            runs,
            context_run,
            sampler,
            split_lines,
            cells,
            ..
        } = map;
        let cells: &[CellDoc] = cells;
        let sampler: &GroundSampler = sampler;
        let mut lines = Vec::new();
        // The picture beneath a deck is never thinned (`BelowDeck::Picture`).
        let context_run = context_run.as_deref_mut().filter(|_| !picture);
        let runs = runs.iter_mut().chain(context_run);
        for run in runs {
            let land = matches!(run.terrain, Terrain::Land);
            // The run's walkable navmesh vertices, by 64-unit cell.
            let mut walk: BTreeMap<(i32, i32), Vec<[f32; 3]>> = BTreeMap::new();
            if land {
                for t in run_triangles(run, cells) {
                    for v in t {
                        walk.entry(((v[0] / 64.0).floor() as i32, (v[1] / 64.0).floor() as i32))
                            .or_default()
                            .push(v);
                    }
                }
            }
            let walked = |b: &[[f32; 3]; 2]| {
                let t = crate::dressing::DRESSING_TOUCH_UNITS;
                let cx =
                    ((b[0][0] - t) / 64.0).floor() as i32..=((b[1][0] + t) / 64.0).floor() as i32;
                cx.clone().any(|x| {
                    (((b[0][1] - t) / 64.0).floor() as i32..=((b[1][1] + t) / 64.0).floor() as i32)
                        .any(|y| {
                            walk.get(&(x, y)).is_some_and(|vs| {
                                vs.iter().any(|v| {
                                    (0..3).all(|k| v[k] >= b[0][k] - t && v[k] <= b[1][k] + t)
                                })
                            })
                        })
                })
            };
            let pieces: Vec<crate::dressing::Piece> = run
                .references
                .iter()
                .filter_map(|r| {
                    // Editor markers are never drawn: neither dressing nor
                    // an anchor.
                    let model = r.model.as_deref().unwrap_or("").to_ascii_lowercase();
                    if model.contains("marker") || r.trigger_volume {
                        return None;
                    }
                    let hash = r.mesh.as_ref()?;
                    let local = *boxes
                        .entry(hash.clone())
                        .or_insert_with(|| mir.mesh(hash).ok().and_then(|m| mesh_box(&m)));
                    let bounds = placed_box(local?, &r.transform.matrix());
                    let ground = land.then(|| ground_slope(sampler, &bounds)).flatten();
                    let key = r.form.to_string();
                    Some(crate::dressing::Piece {
                        anchor: own.contains(&key),
                        key,
                        walk_surface: walked(&bounds),
                        bounds,
                        tilt_deg: crate::dressing::tilt_deg(r.transform.rotation),
                        slope_deg: ground.map(|g| g.0),
                        lift: ground.map(|g| g.1),
                        static_kind: crate::dressing::DRESSING_KINDS
                            .contains(&r.base_kind.as_deref().unwrap_or(""))
                            && !hidden.contains(&r.form.to_string()),
                    })
                })
                .collect();
            let decision = crate::dressing::decide(&pieces);
            // `MF_DRESSING_DEBUG=<text>`: every reference whose base editor
            // id holds the text, as the rule reads it (stderr; a probe).
            if let Ok(probe) = std::env::var("MF_DRESSING_DEBUG") {
                for r in &run.references {
                    let base = r.base_editor_id.clone().unwrap_or_default();
                    if !probe.split(',').any(|p| !p.is_empty() && base.contains(p)) {
                        continue;
                    }
                    let key = r.form.to_string();
                    let p = pieces.iter().find(|p| p.key == key);
                    let verdict = if decision.dropped.contains(&key) {
                        "dropped"
                    } else if decision.kept.contains(&key) {
                        "kept"
                    } else {
                        "painted"
                    };
                    eprintln!(
                        "dressing probe {}: {verdict} {key} {base} kind {:?} mesh {} {:?}",
                        run.label,
                        r.base_kind,
                        r.mesh.is_some(),
                        p.map(|p| (
                            p.bounds,
                            p.walk_surface,
                            p.tilt_deg,
                            p.slope_deg,
                            p.lift,
                            p.anchor,
                            p.dressing()
                        ))
                    );
                }
            }
            if decision.dropped.is_empty() && decision.kept.is_empty() {
                continue;
            }
            let mut by_base: BTreeMap<String, [usize; 2]> = BTreeMap::new();
            for r in &run.references {
                let key = r.form.to_string();
                let slot = if decision.dropped.contains(&key) {
                    0
                } else if decision.kept.contains(&key) {
                    1
                } else {
                    continue;
                };
                by_base
                    .entry(
                        r.base_editor_id
                            .clone()
                            .unwrap_or_else(|| r.base.to_string()),
                    )
                    .or_default()[slot] += 1;
            }
            let mut top: Vec<(&String, &[usize; 2])> = by_base.iter().collect();
            top.sort_by(|a, b| (b.1[0] + b.1[1]).cmp(&(a.1[0] + a.1[1])).then(a.0.cmp(b.0)));
            run.references
                .retain(|r| !decision.dropped.contains(&r.form.to_string()));
            lines.push(format!(
                "{}; by base (dropped/kept): {}",
                decision.line(&run.label),
                top.iter()
                    .take(12)
                    .map(|(b, n)| format!("`{b}` {}/{}", n[0], n[1]))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        split_lines.extend(lines);
    }
    Ok(())
}

/// A hub pocket's ground image with every pixel that shows no land (beyond
/// the worldspace's land, or where the flattened view looks past it)
/// filled from the land (`hub::fill_beyond_land`, contracts 12.6, "No
/// background"); the filled pixels then count as land. Returns the pixels
/// left unfilled (none unless the image holds no land at all).
fn fill_beyond_land(image: &mut map_terrain::GroundImage, palette: &PaletteMap) -> usize {
    let w = image.width as usize;
    let covered: Vec<bool> = image
        .indexed
        .iter()
        .zip(&image.no_land)
        .map(|(&i, &bare)| i != 0 && !bare)
        .collect();
    if !covered.iter().any(|c| *c) {
        return covered.len();
    }
    let unfilled = hub::fill_beyond_land(&mut image.indexed, &covered, w, palette);
    image.no_land.iter_mut().for_each(|bare| *bare = false);
    unfilled
}

/// A mesh's box in its own space.
fn mesh_box(mesh: &nif::StaticMesh) -> Option<[[f32; 3]; 2]> {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for v in mesh.primitives.iter().flat_map(|p| p.positions.iter()) {
        for k in 0..3 {
            b[0][k] = b[0][k].min(v[k]);
            b[1][k] = b[1][k].max(v[k]);
        }
    }
    b[0][0].is_finite().then_some(b)
}

/// The box of `local`'s eight corners placed by `m`.
fn placed_box(local: [[f32; 3]; 2], m: &[[f32; 4]; 3]) -> [[f32; 3]; 2] {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for c in 0..8 {
        let v = [0, 1, 2].map(|k| local[(c >> k) & 1][k]);
        for r in 0..3 {
            let q = m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3];
            b[0][r] = b[0][r].min(q);
            b[1][r] = b[1][r].max(q);
        }
    }
    b
}

/// The ground's slope across a box's corners, degrees, and how far the
/// box's top stands above the highest of them.
fn ground_slope(sampler: &GroundSampler, b: &[[f32; 3]; 2]) -> Option<(f32, f32)> {
    let corners = [
        [b[0][0], b[0][1]],
        [b[1][0], b[0][1]],
        [b[0][0], b[1][1]],
        [b[1][0], b[1][1]],
    ];
    let z: Vec<f32> = corners
        .iter()
        .filter_map(|c| sampler.height(c[0], c[1]))
        .collect();
    if z.len() < 2 {
        return None;
    }
    let high = z.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let rise = high - z.iter().copied().fold(f32::INFINITY, f32::min);
    let run = (b[1][0] - b[0][0]).hypot(b[1][1] - b[0][1]).max(1.0);
    Some((rise.atan2(run).to_degrees(), b[1][2] - high))
}

/// Pure per-map planning output computed on a worker thread before sequential
/// assembly into [`Plan`].
enum PreplannedMap {
    Ready {
        run: Box<MapRun>,
        stairs: Vec<map_builder::StairLink>,
        layout: Option<Box<InteriorLayout>>,
        needs_default_entrance: Option<[f64; 2]>,
    },
    /// Map has explicit districts or triggered an auto-district split and must
    /// run sequentially through [`plan_one`] against the live `taken_stems`
    /// and `extra_map_budget`.
    Sequential,
}

/// Computes the pure per-map portion of [`plan_one`] without mutating [`Plan`].
fn try_preplan_single_map(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    map: &LayerMap,
    world: bool,
) -> Result<PreplannedMap, ConvertError> {
    let one = inputs.for_map(&map.slice);
    if one.districts()?.is_some() {
        return Ok(PreplannedMap::Sequential);
    }
    let mut stairs = Vec::new();
    if map.slice.is_interior() {
        match plan_interior_inner(
            &one,
            mir,
            0,
            &mut stairs,
            InteriorPlanCtx::Preplan { world },
            true,
            None,
        )? {
            InteriorPlanOutcome::Run(run, layout) => Ok(PreplannedMap::Ready {
                run,
                stairs,
                layout: Some(layout),
                needs_default_entrance: None,
            }),
            InteriorPlanOutcome::AutoSplit | InteriorPlanOutcome::NeedsSequential => {
                Ok(PreplannedMap::Sequential)
            }
        }
    } else if needs_focus_fit(&one)? {
        let fitted = focus_fit(&one, mir, maps)?;
        let (mut run, _) = plan_exterior_with(
            &fitted.inputs,
            mir,
            0,
            &mut stairs,
            None,
            Some(fitted.window),
        )?;
        run.build_options.view_box_only = true;
        run.split_lines.extend(fitted.lines);
        Ok(PreplannedMap::Ready {
            run: Box::new(run),
            stairs,
            layout: None,
            needs_default_entrance: one.slice.entrance.is_none().then_some(fitted.centre),
        })
    } else {
        let run = plan_exterior(&one, mir, 0, &mut stairs)?;
        Ok(PreplannedMap::Ready {
            run: Box::new(run),
            stairs,
            layout: None,
            needs_default_entrance: None,
        })
    }
}

/// Plans `indices` of `maps` into `plan` in exact `indices` order, running the
/// pure per-map planning work across up to `inputs.jobs` scoped threads while
/// applying stems, budgets, stairs, further queues and district splits in
/// sequence so output never depends on job count or thread scheduling.
fn plan_selected_maps(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    indices: &[usize],
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let workers = inputs.jobs.clamp(1, indices.len().max(1));
    if workers == 1 || indices.len() <= 1 {
        for &idx in indices {
            let map = &maps[idx];
            let _t = crate::timings::span(format!("plan {}", map.slice.map_stem()));
            plan_one(inputs, mir, maps, map, plan)?;
        }
        return Ok(());
    }
    let world = plan.world;
    let next = AtomicUsize::new(0);
    let mut tagged: Vec<(usize, Result<PreplannedMap, ConvertError>)> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut out = Vec::new();
                        loop {
                            let slot = next.fetch_add(1, Ordering::Relaxed);
                            if slot >= indices.len() {
                                break;
                            }
                            let map = &maps[indices[slot]];
                            let res = try_preplan_single_map(inputs, mir, maps, map, world);
                            out.push((slot, res));
                        }
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| match h.join() {
                    Ok(part) => part,
                    Err(payload) => std::panic::resume_unwind(payload),
                })
                .collect()
        });
    tagged.sort_unstable_by_key(|(slot, _)| *slot);
    for (slot, res) in tagged {
        let map = &maps[indices[slot]];
        match res? {
            PreplannedMap::Ready {
                mut run,
                mut stairs,
                layout,
                needs_default_entrance,
            } => {
                // If this map queued more further-storey maps than remain in
                // the live extra_map_budget, re-plan sequentially so
                // `further::of_scene` sees the exact remaining budget.
                let over_budget = layout
                    .as_ref()
                    .and_then(|l| l.further.as_ref())
                    .is_some_and(|f| f.maps.len() > plan.extra_map_budget);
                if over_budget {
                    plan_one(inputs, mir, maps, map, plan)?;
                    continue;
                }
                let actual_index = plan.maps.len();
                if actual_index == 0
                    && let Some(centre) = needs_default_entrance
                {
                    default_entrance(&mut run, &centre);
                }
                for stair in &mut stairs {
                    for end in &mut stair.ends {
                        end.map += actual_index;
                    }
                }
                let run = *run;
                if let Some(layout) = layout {
                    let one = inputs.for_map(&map.slice);
                    queue_further(plan, &one, *layout, vec![run.stem.clone()], None);
                }
                plan.maps.push(run);
                plan.stairs.extend(stairs);
            }
            PreplannedMap::Sequential => {
                plan_one(inputs, mir, maps, map, plan)?;
            }
        }
    }
    Ok(())
}

/// Plans one map of the layer file (an interior, a split source's
/// districts, or an exterior) at the end of `plan.maps`.
fn plan_one(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    map: &LayerMap,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let one = inputs.for_map(&map.slice);
    let index = plan.maps.len();
    if map.slice.is_interior() {
        if let Some(districts) = one.districts()? {
            plan_interior_districts_explicit(&one, mir, index, &districts, plan)?;
        } else {
            plan_interior(&one, mir, index, plan)?;
        }
    } else if let Some(districts) = one.districts()? {
        plan_districts(&one, mir, index, &districts, plan)?;
    } else if needs_focus_fit(&one)? {
        let fitted = focus_fit(&one, mir, maps)?;
        let (mut run, _) = plan_exterior_with(
            &fitted.inputs,
            mir,
            index,
            &mut plan.stairs,
            None,
            Some(fitted.window),
        )?;
        run.build_options.view_box_only = true;
        run.split_lines.extend(fitted.lines);
        if index == 0 && one.slice.entrance.is_none() {
            default_entrance(&mut run, &fitted.centre);
        }
        plan.maps.push(run);
    } else {
        let run = plan_exterior(&one, mir, index, &mut plan.stairs)?;
        plan.maps.push(run);
    }
    Ok(())
}

/// Target B's floorplate on every painted elevation (contracts 12.4,
/// "Floorplate"): its walkable hexes are the walk pass's (the run's walkable
/// mask, `landmark_walkers` else its open hexes, the navmesh's before
/// anything blocks), less the pockets the coherent routes close and, on a
/// map closed to its camera box, the hexes outside it; its thresholds are
/// the door hexes and the landings of the crossings kept (`Run::thresholds`,
/// else the door hexes). The painted walls are not known before slicing: a
/// wall hex the plate counts walkable gets its floor raised to upright
/// geometry by the slicer and its blocker from the build, as before.
fn apply_floorplate(plan: &mut Plan) {
    for map in &mut plan.maps {
        let Some(settings) = map.backdrop.clone() else {
            continue;
        };
        let frame = map_builder::walk::Frame::new(&map.window, &map.projection).ok();
        let mut doors: BTreeMap<u8, Vec<i32>> = BTreeMap::new();
        if let Some(frame) = &frame {
            for r in &map.references {
                if r.base_kind.as_deref() != Some("DOOR") || r.flags.deleted {
                    continue;
                }
                let [x, y, _] = r.transform.position;
                if let Some(h) = frame.hex_of_source(f64::from(x), f64::from(y)) {
                    doors
                        .entry(reference_elevation(map, r))
                        .or_default()
                        .push(h);
                }
            }
        }
        let boxed = map.build_options.view_box_only;
        for run in &mut map.runs {
            let e = run.elevation;
            let closed: BTreeSet<i32> = map
                .build_options
                .routes
                .as_ref()
                .and_then(|p| p.elevations.get(usize::from(e)))
                .map(|r| r.closed.iter().copied().collect())
                .unwrap_or_default();
            let mask: Vec<i32> = match &run.slicer_config.landmark_walkers {
                Some(w) => w.iter().copied().collect(),
                None => run.slicer_config.open_hexes.iter().copied().collect(),
            };
            let walkable: Vec<i32> = mask
                .into_iter()
                .filter(|h| !closed.contains(h))
                .filter(|h| !boxed || map_builder::inside_view_border(*h))
                .collect();
            let mut thresholds = if run.thresholds.is_empty() {
                doors.get(&e).cloned().unwrap_or_default()
            } else {
                run.thresholds.clone()
            };
            thresholds.sort_unstable();
            thresholds.dedup();
            if let Some(config) = run.slicer_config.backdrop.as_mut() {
                config.floorplate =
                    crate::backdrop_stage::floorplate(&settings, walkable, thresholds);
            }
        }
    }
}

/// Target B on every map whose target is `backdrop`: each run's slicer
/// paints its elevation ([`crate::backdrop_stage::slicer_config`]), the
/// interactive and hidden references staying objects; the lower-level
/// context comes from the composer (the finished elevation below), not
/// from floor tiles. Nothing changes on a map of the tile target.
fn apply_backdrop(plan: &mut Plan, mir: &Mir, sim_on: bool) -> Result<(), ConvertError> {
    let mut activation: Option<std::sync::Arc<BTreeSet<mir::FormKey>>> = None;
    for map in &mut plan.maps {
        map.backdrop = map.inputs.backdrop()?;
        let activation: &BTreeSet<mir::FormKey> =
            activation.get_or_insert_with(|| crate::backdrop_stage::activation_named(mir));
        let map_sim = sim_on || map.inputs.sim_on();
        let Some(settings) = map.backdrop.clone() else {
            // Target A: the same use and talk flags (contracts 12.4,
            // "Interaction", item 2), and nothing else of Target B.
            map.build_options.interaction = Some(crate::backdrop_stage::prototype_flags(
                mir,
                &map.references,
                activation,
                map_sim,
            )?);
            continue;
        };
        let settings = &settings;
        // Every interactive reference stays an object (contracts 12.4,
        // "Interaction"); terminals and scripted activators are usable.
        let (all, usable) = crate::backdrop_stage::interaction(
            mir,
            &map.references,
            &map.build_options.interactive,
            activation,
            map_sim,
        )?;
        map.build_options.interactive = all;
        map.build_options.interaction = Some(map_builder::Interaction {
            usable,
            ..map_builder::Interaction::default()
        });
        let interactive: BTreeSet<String> = map
            .build_options
            .interactive
            .iter()
            .chain(map.build_options.hidden.iter())
            .cloned()
            .collect();
        let indoors = map.interior.is_some();
        // An interactive reference is an object on its own elevation only
        // (contracts 12.4, "Interaction"): a storey's or a level's copy of
        // a container, item, terminal or activator that stands on another
        // is neither placed nor painted there. Doors keep their own rule
        // (`Run::doors`: drawn as scenery on the other elevations).
        let own: BTreeMap<String, u8> = map
            .references
            .iter()
            .filter(|r| {
                let key = r.form.to_string();
                map.build_options.interactive.contains(&key)
                    && r.base_kind.as_deref() != Some("DOOR")
            })
            .map(|r| (r.form.to_string(), reference_elevation(map, r)))
            .collect();
        let mut copies_dropped = 0usize;
        for run in &mut map.runs {
            let e = run.elevation;
            let before = run.references.len();
            run.references
                .retain(|r| own.get(&r.form.to_string()).is_none_or(|home| *home == e));
            copies_dropped += before - run.references.len();
        }
        if copies_dropped > 0 {
            map.split_lines.push(format!(
                "Target B: {copies_dropped} copies of interactive references on elevations \
                 they do not stand on left out (each is an object on its own elevation only)"
            ));
        }
        // The approach side of each interactive object: its front, from
        // its rotation (contracts 12.4, "Interaction").
        let (facing, line) = approach_facing(map);
        map.build_options.approach_facing = facing;
        map.split_lines.push(line);
        let water_types = crate::backdrop_stage::water_types(mir, &map.references)?;
        let cell_water = crate::backdrop_stage::cell_water(
            mir,
            (!indoors).then_some(map.worldspace.as_str()),
            &map.cells,
        )?;
        let fields: Vec<(u8, Vec<[[f32; 3]; 3]>)> = map
            .runs
            .iter()
            .map(|run| (run.elevation, run_triangles(run, &map.cells)))
            .collect();
        for (r, run) in map.runs.iter_mut().enumerate() {
            // Indoors the storey's floor; outdoors each reference's own
            // ground (the terrain under it, or on a level above the
            // ground its origin: one height cannot serve a level whose
            // decks stand at many).
            let floor_z = match run.terrain {
                Terrain::Blank(z) if indoors => Some(z),
                _ => None,
            };
            let mut config =
                crate::backdrop_stage::slicer_config(settings, interactive.clone(), floor_z);
            config.water_types = water_types.clone();
            config.cell_water = cell_water.clone();
            let triangles = &fields[r].1;
            // Flattened floors: one floor reference per painted elevation,
            // the band's floor far from the navmesh, the terrain on an
            // exterior's ground level.
            if settings.floor_mode == crate::target_b::FloorMode::NavmeshFlat {
                let reference = match run.terrain {
                    Terrain::Land => {
                        crate::backdrop_stage::floor_reference(triangles, None, Some(&map.sampler))
                    }
                    Terrain::Blank(z) => {
                        crate::backdrop_stage::floor_reference(triangles, Some(z), None)
                    }
                };
                config.floor_mode = map_slicer::FloorMode::NavmeshFlat(reference);
            }
            // The structural filter: decks and their supports against the
            // floors of the elevations above.
            let upper: Vec<map_slicer::FloorField> = fields
                .iter()
                .filter(|(e, t)| *e > run.elevation && !t.is_empty())
                .map(|(_, t)| {
                    map_slicer::FloorField::from_triangles(
                        t,
                        crate::backdrop_stage::FLOOR_FIELD_CELL,
                    )
                })
                .collect();
            config.structure = crate::backdrop_stage::structure(settings, upper);
            if settings.local_floor_cut {
                let triangles = triangles.clone();
                config.floor_field = match run.terrain {
                    // The ground level: the navmesh near it, the terrain
                    // elsewhere (stilts stand on the terrain).
                    Terrain::Land => Some(crate::backdrop_stage::ground_field(
                        &triangles,
                        &map.sampler,
                        &map.window,
                    )),
                    Terrain::Blank(z) => {
                        crate::backdrop_stage::floor_field(settings, &triangles, Some(z))
                    }
                };
            }
            run.slicer_config.backdrop = Some(config);
            run.context = None;
        }
    }
    Ok(())
}

/// The approach side of every interactive object of `map`, as a hex
/// direction by reference (`BuildOptions::approach_facing`), and the
/// report's line on how it was found.
///
/// A door with a teleport faces where a traveller arriving through it
/// stands (its partner door's arrival point, on this side). Each door's
/// arrival direction is also compared with its own local `+Y` and `-Y`
/// axes (`walk::Frame::orientation_of_yaw` reads `+Y` at the reference's
/// yaw) and the count reported: on real data the two split about evenly,
/// so no other object gets a facing from its rotation.
fn approach_facing(map: &MapRun) -> (BTreeMap<String, u8>, String) {
    let mut out = BTreeMap::new();
    let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) else {
        return (out, "approach facing: no frame".to_owned());
    };
    let own: BTreeSet<String> = map
        .cells
        .iter()
        .flat_map(|c| c.references.iter().map(|r| r.form.to_string()))
        .collect();
    let partners: BTreeMap<String, [f32; 3]> = map
        .builder_cells
        .iter()
        .flat_map(|c| c.references.iter())
        .filter(|d| !own.contains(&d.form.to_string()))
        .filter_map(|d| {
            d.teleport
                .as_ref()
                .map(|t| (d.form.to_string(), t.position))
        })
        .collect();
    let facing_of = |dx: f64, dy: f64| frame.orientation_of_yaw(dx.atan2(dy) as f32);
    let (mut plus, mut minus) = (0usize, 0usize);
    let mut doors = BTreeMap::new();
    for r in &map.references {
        let Some(t) = &r.teleport else { continue };
        let Some(arrival) = partners.get(&t.door.to_string()) else {
            continue;
        };
        let [ax, ay] = map.yaw.apply_xy(arrival[0], arrival[1]);
        let [x, y, _] = r.transform.position;
        let (dx, dy) = (f64::from(ax - x), f64::from(ay - y));
        if dx.hypot(dy) < 1.0 {
            continue;
        }
        let yaw = f64::from(r.transform.rotation[2]);
        let along = dx * yaw.sin() + dy * yaw.cos();
        if along > 0.0 {
            plus += 1;
        } else {
            minus += 1;
        }
        if let Some(f) = facing_of(dx, dy) {
            doors.insert(r.form.to_string(), f);
        }
    }
    // The models' front axis is not one: on the real Megaton the teleport
    // doors split about evenly between local +Y and -Y, so a rotation tells
    // nothing about which side of a terminal or container is its front.
    // Only the doors' arrival sides are used; every other object keeps the
    // shortest way from any side.
    for (key, f) in &doors {
        if map.build_options.interactive.contains(key) {
            out.insert(key.clone(), *f);
        }
    }
    (
        out.clone(),
        format!(
            "approach facing: {} teleport doors face their arrival point; of them {plus} have it \
             along local +Y and {minus} along -Y, so a rotation does not tell a model's front: \
             the other objects get no facing",
            out.len()
        ),
    )
}

/// The walkable navmesh triangles of one run's elevation (in the scene's
/// turned space): an exterior level's own, an interior storey's own (or
/// those inside its band), else every triangle of the cells.
fn run_triangles(run: &Run, cells: &[CellDoc]) -> Vec<[[f32; 3]; 3]> {
    if let Some(level) = &run.level {
        return crate::backdrop_stage::walkable_triangles(cells, |form, i, _| {
            level.triangles.contains(&(form.to_owned(), i))
        });
    }
    if let Some(interior) = &run.interior {
        let mut tris = if let Some(own) = &interior.triangles {
            crate::backdrop_stage::walkable_triangles(cells, |form, i, _| {
                own.contains(&(form.to_owned(), i))
            })
        } else {
            let (lo, hi) = (
                interior.floor_z - interior.below,
                interior.floor_z + interior.above,
            );
            crate::backdrop_stage::walkable_triangles(cells, |_, _, t| {
                t.iter().all(|p| p[2] >= lo && p[2] <= hi)
            })
        };
        if !interior.islands.is_empty() {
            for tri in &mut tris {
                let cx = (tri[0][0] + tri[1][0] + tri[2][0]) / 3.0;
                let cy = (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0;
                let local_z = interior.floor_z_at(cx, cy);
                let shift = interior.floor_z - local_z;
                if shift != 0.0 {
                    for v in tri.iter_mut() {
                        v[2] += shift;
                    }
                }
            }
        }
        return tris;
    }
    crate::backdrop_stage::walkable_triangles(cells, |_, _, _| true)
}

/// The elevation of `map` a reference stands on: indoors the storey whose
/// floor is nearest under it; on an exterior split into levels the highest
/// level above the ground whose run holds it; else 0.
fn reference_elevation(map: &MapRun, reference: &mir::Reference) -> u8 {
    if map.interior.is_some() {
        return interior_reference_elevation(
            &map.window,
            &map.projection,
            &map.runs,
            reference.transform.position,
        );
    }
    let key = reference.form.to_string();
    map.runs
        .iter()
        .filter(|r| r.elevation > 0 && r.references.iter().any(|x| x.form.to_string() == key))
        .map(|r| r.elevation)
        .max()
        .unwrap_or(0)
}

fn interior_reference_elevation(
    window: &MapWindow,
    projection: &Projection,
    runs: &[Run],
    position: [f32; 3],
) -> u8 {
    let [x, y, z] = position;
    // The highest storey at or under it whose walkable floor lies under
    // it (its hex or one within two steps walkable there): a box on a
    // high shelf of the lower storey stands on that storey, not on the
    // storey above whose floor height is nearer. When no walkable
    // elevation has its floor at or under the reference (a dipped stair
    // flight or joined landing), prefer the walkable elevation nearest in
    // height before falling back to non-walkable elevations.
    if let Ok(frame) = map_builder::walk::Frame::new(window, projection)
        && let Some(hex) = frame.hex_of_source(f64::from(x), f64::from(y))
    {
        let near: Vec<i32> = std::iter::once(hex)
            .chain(map_builder::walk::neighbours(hex))
            .flat_map(|h| std::iter::once(h).chain(map_builder::walk::neighbours(h)))
            .collect();
        let mut best: Option<(f32, u8)> = None;
        let mut best_walkable: Option<(f32, u8)> = None;
        for run in runs {
            let (Some(i), Some(walkers)) = (&run.interior, &run.slicer_config.landmark_walkers)
            else {
                continue;
            };
            if !near.iter().any(|h| walkers.contains(h)) {
                continue;
            }
            let fz = i.floor_z_at(x, y);
            let dist = (z - fz).abs();
            if best_walkable.is_none_or(|(d, _)| dist < d) {
                best_walkable = Some((dist, run.elevation));
            }
            if z < fz - i.below {
                continue;
            }
            if best.is_none_or(|(f, _)| fz > f) {
                best = Some((fz, run.elevation));
            }
        }
        if let Some((_, e)) = best.or(best_walkable) {
            return e;
        }
    }
    let mut best: Option<(f32, u8)> = None;
    for run in runs {
        let Some(i) = &run.interior else { continue };
        let fz = i.floor_z_at(x, y);
        let d = z - fz;
        // Under the floor counts only within its band.
        let score = if d >= -i.below {
            d.abs()
        } else {
            1.0e6 + d.abs()
        };
        if best.is_none_or(|(s, _)| score < s) {
            best = Some((score, run.elevation));
        }
    }
    best.map_or(0, |(_, e)| e)
}

/// Coherent routes (`[routes] coherent_routes`, contracts 12.4 "Routes"):
/// per map with them on, the circulation plan over each elevation's
/// walkable hexes, its stairs, its entrance and its destinations (named
/// people, quest or script objects, teleport doors, terminals, primary
/// containers), planned before slicing. The plan goes to the build
/// (`BuildOptions::routes`) and, on a painted map, its corridor to each
/// elevation's slicer as the walkway tone (`RouteTone`).
fn apply_routes(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    let records = mir.records().map_err(stage)?;
    let referenced = crate::cache::referenced_refs(mir).unwrap_or_default();
    for m in 0..plan.maps.len() {
        let settings = plan.maps[m].inputs.target_b()?.routes;
        if !settings.coherent_routes {
            continue;
        }
        let map = &plan.maps[m];
        let frame = map_builder::walk::Frame::new(&map.window, &map.projection).map_err(stage)?;
        let elevations = map
            .runs
            .iter()
            .map(|r| usize::from(r.elevation) + 1)
            .max()
            .unwrap_or(1);
        let mut walkable = vec![vec![false; 40_000]; elevations];
        for run in &map.runs {
            let hexes: Vec<i32> = match &run.slicer_config.landmark_walkers {
                Some(w) => w.iter().copied().collect(),
                None => run.slicer_config.open_hexes.iter().copied().collect(),
            };
            walkable[usize::from(run.elevation)] = map_builder::routes::mask(&hexes);
        }
        let (destinations, occupied, doors) = route_lists(map, &records, &referenced, &frame, None);
        // The exterior's entrance point, else an interior storey's (the
        // storey that holds the entrance, `InteriorBuild::entrance_near`).
        let interior_entrance = map.runs.iter().find_map(|r| {
            r.interior
                .as_ref()
                .and_then(|i| i.entrance_near)
                .map(|p| (r.elevation, p))
        });
        let entrances: Vec<(u8, i32)> = map
            .build_options
            .entrance_near
            .map(|p| (map.entrance_elevation.unwrap_or(0), p))
            .or(interior_entrance)
            .and_then(|(e, [x, y])| {
                frame
                    .hex_of_source(f64::from(x), f64::from(y))
                    .map(|h| (e, h))
            })
            .into_iter()
            .collect();
        let input = map_builder::routes::RouteInput {
            map: m,
            frame: &frame,
            walkable: &walkable,
            stairs: &plan.stairs,
            entrances,
            destinations,
            occupied,
            options: map_builder::routes::RouteOptions {
                widen_hexes: settings.widen_hexes,
                max_crossings: settings.max_crossings as usize,
                min_crossing_spacing_hexes: settings.min_crossing_spacing_hexes as i32,
                prune_dead_ends: settings.prune_dead_ends,
                dead_end_max_hexes: settings.dead_end_max_hexes as usize,
                dead_end_neck_hexes: settings.dead_end_neck_hexes as usize,
                ..map_builder::routes::RouteOptions::default()
            },
        };
        let routes = map_builder::routes::plan_routes(&input)
            .map_err(|e| stage(format!("{}: coherent routes: {e}", map.stem)))?;
        let kept: Vec<(u8, i32)> = routes
            .contacts
            .iter()
            .filter(|c| {
                matches!(
                    c.state,
                    map_builder::routes::ContactState::Canonical
                        | map_builder::routes::ContactState::Foreign
                )
            })
            .flat_map(|c| {
                c.elevations
                    .iter()
                    .zip(c.hexes.iter())
                    .filter_map(|(e, h)| h.map(|h| (*e, h)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let map = &mut plan.maps[m];
        for run in &mut map.runs {
            let e = run.elevation;
            let mut thresholds: Vec<i32> = doors
                .iter()
                .chain(kept.iter())
                .filter(|(de, _)| *de == e)
                .map(|(_, h)| *h)
                .collect();
            thresholds.sort_unstable();
            thresholds.dedup();
            if let Some(config) = run.slicer_config.backdrop.as_mut() {
                config.routes = Some(crate::backdrop_stage::route_tone(
                    &settings,
                    &routes,
                    e,
                    thresholds.clone(),
                ));
            }
            run.thresholds = thresholds;
        }
        map.build_options.routes = Some(std::sync::Arc::new(routes));
        map.routes = Some(settings);
    }
    Ok(())
}

/// [`route_lists`]: the destinations, the occupied hexes and the door
/// hexes, each with its elevation.
type RouteLists = (
    Vec<map_builder::routes::RouteDestination>,
    Vec<(u8, i32)>,
    Vec<(u8, i32)>,
);

/// The coherent routes' lists of one planned map (contracts 12.4,
/// "Routes"): its destinations, the hexes its interactive references
/// occupy, and its door hexes, each with its elevation. With `focus` (the
/// focus fit, `focus_fit`) only the destinations the layer is about:
/// teleport doors into one of the layer's other maps (`focus` holds their
/// cells' editor ids, lowercase), named people, terminals and the objects
/// a quest or script names; no container.
fn route_lists(
    map: &MapRun,
    records: &mir::Records,
    referenced: &BTreeSet<mir::FormKey>,
    frame: &map_builder::walk::Frame,
    focus: Option<&BTreeSet<String>>,
) -> RouteLists {
    let hex_of = |r: &mir::Reference| {
        let [x, y, _] = r.transform.position;
        frame.hex_of_source(f64::from(x), f64::from(y))
    };
    let label = |r: &mir::Reference| {
        r.editor_id
            .clone()
            .or_else(|| r.base_editor_id.clone())
            .unwrap_or_else(|| r.form.to_string())
    };
    let mut destinations = Vec::new();
    let mut occupied = Vec::new();
    let mut doors: Vec<(u8, i32)> = Vec::new();
    for r in &map.references {
        if r.flags.deleted {
            continue;
        }
        let Some(hex) = hex_of(r) else { continue };
        let elevation = reference_elevation(map, r);
        let kind = r.base_kind.as_deref().unwrap_or("");
        let base = records.base_object(&r.base).ok().flatten();
        let scripted = base.as_ref().is_some_and(|b| b.script.is_some());
        let named = base
            .as_ref()
            .and_then(|b| b.name.clone())
            .filter(|n| !n.trim().is_empty());
        if crate::backdrop_stage::INTERACTIVE_KINDS.contains(&kind) {
            occupied.push((elevation, hex));
        }
        if kind == "DOOR" {
            doors.push((elevation, hex));
        }
        let into_layer = |t: &mir::TeleportDoc| {
            focus.is_none_or(|cells| {
                t.cell
                    .as_ref()
                    .and_then(|c| c.editor_id.as_deref())
                    .is_some_and(|id| cells.contains(&id.to_ascii_lowercase()))
            })
        };
        let destination = if kind == "NPC_" && !r.flags.initially_disabled && named.is_some() {
            Some((map_builder::routes::DestinationKind::Npc, named.clone()))
        } else if r.teleport.as_ref().is_some_and(into_layer) {
            Some((map_builder::routes::DestinationKind::TeleportDoor, None))
        } else if kind == "TERM" {
            Some((map_builder::routes::DestinationKind::Terminal, None))
        } else if kind == "CONT"
            && focus.is_none()
            && (r.lock.is_some() || r.owner.is_some() || scripted || referenced.contains(&r.form))
        {
            Some((map_builder::routes::DestinationKind::Container, None))
        } else if referenced.contains(&r.form)
            && (crate::backdrop_stage::INTERACTIVE_KINDS.contains(&kind)
                || crate::backdrop_stage::SCRIPTED_KINDS.contains(&kind))
        {
            Some((map_builder::routes::DestinationKind::QuestObject, None))
        } else {
            None
        };
        if let Some((kind, name)) = destination {
            destinations.push(map_builder::routes::RouteDestination {
                hex,
                elevation,
                kind,
                label: name.unwrap_or_else(|| label(r)),
            });
        }
    }
    (destinations, occupied, doors)
}

/// Target B: the ground of run `r` of `map` as one image
/// (`map_terrain::build_ground_image`), with the same land, tone and
/// overlays (the slicer's flat ground meshes and, indoors, its baked floor)
/// as the tile ground of Target A.
fn ground_image(
    inputs: &Inputs,
    mir: &Mir,
    palette_map: &PaletteMap,
    map: &MapRun,
    r: usize,
) -> Result<map_terrain::GroundImage, ConvertError> {
    ground_image_of(inputs, mir, palette_map, map, &map.runs[r], false)
}

/// [`ground_image`] of `run` (one of `map`'s runs or its context run).
/// With `land`, the worldspace's land is drawn even under a level above the
/// ground (a hub pocket's world below: no flat fill where nothing else
/// paints).
fn ground_image_of(
    inputs: &Inputs,
    mir: &Mir,
    palette_map: &PaletteMap,
    map: &MapRun,
    run: &Run,
    land: bool,
) -> Result<map_terrain::GroundImage, ConvertError> {
    let terrain = if land { Terrain::Land } else { run.terrain };
    let sliced = run.sliced.as_ref().expect("sliced above");
    let overlays: Vec<map_terrain::Overlay<'_>> = sliced
        .overlays
        .iter()
        .map(|o| map_terrain::Overlay {
            origin: o.origin,
            width: o.width,
            height: o.height,
            rgba: &o.rgba,
        })
        .collect();
    let _t = crate::timings::span(format!("ground image {}", run.label));
    let options = map_terrain::TerrainOptions {
        library_cap: map_terrain::TerrainOptions::default().library_cap,
        jobs: inputs.jobs,
        texture_lod_bias: map::GROUND_LOD_BIAS,
        blank_without_land: matches!(terrain, Terrain::Blank(_)),
        tone: map::terrain_tone(
            &map.inputs.slice,
            &run.slicer_config,
            map.readability.ground_calm,
        ),
        vertex_color_floor: map.inputs.slice.vertex_color_floor.unwrap_or(0.0),
        ..map_terrain::TerrainOptions::default()
    };
    // Coherent routes: the same walkway tone as the painted statics.
    let corridor: &[i32] = map
        .build_options
        .routes
        .as_ref()
        .map_or(&[][..], |p| p.corridor(run.elevation));
    let route = map.routes.as_ref().map(|r| map_terrain::GroundRoute {
        corridor_hexes: corridor,
        threshold_hexes: &run.thresholds,
        floor_lift: r.route_floor_lift as f32,
        off_route_calm: r.off_route_calm as f32,
    });
    let land = map_terrain::MirLand {
        mir,
        worldspace: &map.worldspace,
    };
    let blank = map_terrain::MemoryLand::default();
    let flat;
    let (source, sampler): (&dyn map_terrain::LandSource, &GroundSampler) = match terrain {
        Terrain::Blank(z) => {
            flat = GroundSampler::flat(z);
            (&blank, &flat)
        }
        Terrain::Land => (&land, &map.sampler),
    };
    // Flattened floors and the floorplate: the slicer's own, so that the
    // ground and the painted floor meet without a seam.
    let config = run.slicer_config.backdrop.as_ref();
    let paint = map_terrain::GroundPaint {
        route: route.as_ref(),
        flatten: config.and_then(|c| c.floor_mode.reference()),
        floorplate: config.and_then(|c| c.floorplate.as_ref()),
        water: config.and_then(|c| c.cell_water.as_ref()),
    };
    let image = map_terrain::build_ground_image_painted(
        source,
        &map.window,
        sampler,
        &map.projection,
        &map.calibration,
        palette_map,
        &overlays,
        &options,
        &paint,
    );
    image.map_err(|e| stage(format!("{}: {e}", run.label)))
}

/// The layer's under-floor tile budget and its split (contracts 12.4,
/// "Under-floor tiles").
struct UnderBudget {
    /// The option (`under_floor_tile_cap`, the smallest of the painted
    /// maps'), what the tile list has free, the Target A ground tiles
    /// reserved, and the budget: `min(option, free - reserve - target_a)`.
    option: usize,
    free: usize,
    target_a: usize,
    budget: usize,
    /// Each painted run's share, by (map, run).
    shares: BTreeMap<(usize, usize), usize>,
}

impl UnderBudget {
    fn line(&self) -> String {
        format!(
            "under-floor budget (layer): {} tiles = min(option {}, {} free in the tile list - {} \
             reserve - {} Target A ground tiles), split over {} painted elevations by fade pixels",
            self.budget,
            self.option,
            self.free,
            map_builder::UNDER_FLOOR_TILE_RESERVE,
            self.target_a,
            self.shares.len()
        )
    }
}

fn under_floor_budget(plan: &Plan, order: &[(usize, usize)], free: usize) -> UnderBudget {
    let option = plan
        .maps
        .iter()
        .filter_map(|m| m.backdrop.as_ref())
        .map(|b| b.under_floor_tile_cap as usize)
        .min()
        .unwrap_or(map_builder::UNDER_FLOOR_TILE_CAP);
    let target_a: usize = plan
        .maps
        .iter()
        .filter(|m| m.backdrop.is_none())
        .flat_map(|m| m.runs.iter().map(|r| r.tile_cap))
        .sum();
    let budget = option.min(free.saturating_sub(map_builder::UNDER_FLOOR_TILE_RESERVE + target_a));
    let mut keys = Vec::new();
    let mut weights = Vec::new();
    for &(m, r) in order {
        let map = &plan.maps[m];
        if !map.backdrop.as_ref().is_some_and(|b| b.fade_floor_tiles()) {
            continue;
        }
        let fade = map.runs[r]
            .sliced
            .as_ref()
            .and_then(|s| s.backdrop.as_ref())
            .map_or(0, |b| b.fade.iter().filter(|f| **f != 0).count());
        keys.push((m, r));
        weights.push(fade);
    }
    let split = if weights.iter().sum::<usize>() == 0 {
        vec![0; keys.len()]
    } else {
        shares(budget, &weights)
    };
    UnderBudget {
        option,
        free,
        target_a,
        budget,
        shares: keys.into_iter().zip(split).collect(),
    }
}

/// Plans the districts of one exterior map (contracts 12.3, the steps of
/// `map_builder::districts`): the whole source once, for its walkable
/// ground per elevation; the split; then one map per district, each with
/// its fitted window and the whole source's levels, its stairs the whole
/// source's moved to the district owning each landing.
fn plan_districts(
    inputs: &Inputs,
    mir: &Mir,
    first: usize,
    districts: &crate::target_b::Districts,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    use map_builder::districts as d;
    let stem = inputs.slice.map_stem();
    let mut whole_stairs = Vec::new();
    let (whole, levels) = plan_exterior_with(inputs, mir, first, &mut whole_stairs, None, None)?;
    let frame = map_builder::walk::Frame::new(&whole.window, &whole.projection).map_err(stage)?;
    let masks: Vec<Vec<bool>> = whole
        .runs
        .iter()
        .map(|run| {
            let mut mask = vec![false; 40_000];
            for &h in run.slicer_config.landmark_walkers.iter().flatten() {
                if let Some(m) = usize::try_from(h).ok().and_then(|h| mask.get_mut(h)) {
                    *m = true;
                }
            }
            mask
        })
        .collect();
    let samples = d::WalkSamples::from_masks(&frame, &masks);
    let spec = match districts.cuts {
        crate::target_b::Cuts::Auto(n) => d::SplitSpec::Auto(n as usize),
        crate::target_b::Cuts::Polygons => d::SplitSpec::Polygons(
            districts
                .districts
                .iter()
                .map(|x| x.polygon.clone())
                .collect(),
        ),
    };
    let w = &whole.window;
    let centre = [w.x_west + w.size * 0.5, w.y_north - w.size * 0.5];
    let split = d::plan_split(&d::SplitRequest {
        name: &stem,
        spec: &spec,
        samples: &samples,
        projection: &whole.projection,
        yaw: &whole.yaw,
        centre,
        margin_hexes: districts.margin_hexes as i32,
        min_share: d::MIN_SHARE,
    })
    .map_err(|e| stage(format!("{stem}: districts: {e}")))?;
    let mut lines = whole.split_lines.clone();
    lines.extend(split.lines());
    for line in split.lines() {
        eprintln!("districts: {stem}: {line}");
    }
    let exclusive = exclusive_of(mir, &whole.references);
    // The slice's entrance belongs to the district owning it; another
    // district's is its own `entrance`, else none (the builder takes the
    // walkable hex nearest the window's centre).
    let parent_entrance = inputs.slice.entrance.map(|[x, y]| whole.yaw.apply_xy(x, y));
    let entrance_owner =
        parent_entrance.and_then(|[x, y]| split.split.owner_of([f64::from(x), f64::from(y)]));
    let mut indices = Vec::new();
    for (k, (spec, fitted)) in districts.districts.iter().zip(&split.districts).enumerate() {
        let mut one = inputs.clone();
        one.slice.map = Some(spec.map.clone());
        one.slice.entrance = match spec.entrance {
            Some([x, y]) => Some([x as f32, y as f32]),
            None if entrance_owner == Some(k) => inputs.slice.entrance,
            None => None,
        };
        let index = plan.maps.len();
        let (mut run, _) = plan_exterior_with(
            &one,
            mir,
            index,
            &mut Vec::new(),
            Some(&DistrictInput {
                window: fitted.window,
                levels: levels.as_ref(),
            }),
            None,
        )?;
        if one.slice.entrance.is_none() {
            run.build_options.entrance_near = None;
        }
        let mut build = split.build(k);
        build.exclusive = exclusive.clone();
        run.build_options.district = Some(build);
        run.district = Some(DistrictOf {
            split: split.split.clone(),
            index: k,
            of: split.districts.len(),
            lines: if k == 0 { lines.clone() } else { Vec::new() },
        });
        if k == 0 {
            run.split_lines = lines.clone();
        }
        indices.push(index);
        plan.maps.push(run);
    }
    let (stairs, dropped) = d::assign_stairs(&whole_stairs, &split.split, first, &indices);
    plan.stairs.extend(stairs);
    if let Some(map) = plan.maps.get_mut(first) {
        map.split_lines.extend(dropped);
    }
    Ok(())
}

/// Plans an interior map with explicit `[[maps.districts]]` (contracts 12.3).
fn plan_interior_districts_explicit(
    inputs: &Inputs,
    mir: &Mir,
    first: usize,
    districts: &crate::target_b::Districts,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    use map_builder::districts as d;
    let stem = inputs.slice.map_stem();
    let mut whole_stairs = Vec::new();
    let (whole, layout) = plan_interior_with(inputs, mir, first, &mut whole_stairs, plan, None)?;
    let whole_frame =
        map_builder::walk::Frame::new(&whole.window, &whole.projection).map_err(stage)?;
    let masks = interior_walk_masks(&whole);
    let samples = d::WalkSamples::from_masks(&whole_frame, &masks);
    let spec = match districts.cuts {
        crate::target_b::Cuts::Auto(n) => d::SplitSpec::Auto(n as usize),
        crate::target_b::Cuts::Polygons => d::SplitSpec::Polygons(
            districts
                .districts
                .iter()
                .map(|x| x.polygon.clone())
                .collect(),
        ),
    };
    let w = &whole.window;
    let centre = [w.x_west + w.size * 0.5, w.y_north - w.size * 0.5];
    let split = d::plan_split(&d::SplitRequest {
        name: &stem,
        spec: &spec,
        samples: &samples,
        projection: &whole.projection,
        yaw: &whole.yaw,
        centre,
        margin_hexes: districts.margin_hexes as i32,
        min_share: d::MIN_SHARE,
    })
    .map_err(|e| stage(format!("{stem}: districts: {e}")))?;
    let stems: Vec<String> = districts.districts.iter().map(|s| s.map.clone()).collect();
    let entrances: Vec<Option<[f32; 2]>> = districts
        .districts
        .iter()
        .map(|s| s.entrance.map(|[x, y]| [x as f32, y as f32]))
        .collect();
    let Some((runs, stairs, dropped, _)) = finish_interior_districts(
        inputs,
        mir,
        first,
        plan,
        &whole,
        &layout,
        &whole_stairs,
        &split,
        &stems,
        &entrances,
        None,
        None,
        false,
    )?
    else {
        return Err(stage(format!(
            "{stem}: districts: at least one district owns no walkable ground"
        )));
    };
    queue_further(plan, inputs, layout, stems, Some(split.split.clone()));
    plan.maps.extend(runs);
    plan.stairs.extend(stairs);
    if let Some(map) = plan.maps.get_mut(first) {
        map.split_lines.extend(dropped);
    }
    Ok(())
}

/// Next free automatic stem for district `district_index` (`>= 1`) of a
/// split interior map. When `parent` already ends in two ASCII digits (a
/// collision stem assigned by the world partitioner), derives an 8-character
/// `<4-char prefix><2 digits>d<k+1>` stem so `--areas` targeted builds and
/// whole-world builds assign the exact same district stem regardless of
/// unrelated maps in the layer. Falls back to [`auto_stem`] otherwise.
fn next_district_stem(parent: &str, district_index: usize, taken: &BTreeSet<String>) -> String {
    let bytes = parent.as_bytes();
    if bytes.len() >= 6
        && bytes[bytes.len() - 2].is_ascii_digit()
        && bytes[bytes.len() - 1].is_ascii_digit()
        && district_index < 9
    {
        let candidate = format!(
            "{}{}{}d{}",
            &parent[..4],
            bytes[bytes.len() - 2] as char,
            bytes[bytes.len() - 1] as char,
            district_index + 1
        );
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    auto_stem(parent, "", taken)
}

/// Automatically splits an oversized or crowded whole-world interior into
/// linked district sub-maps (F1.3, F1.1, contracts 12.3) so its
/// `units_per_hex` stays at or below `cap.max_units` (at most
/// [`MAX_VIEW_BOX_UNITS_PER_HEX`]). Returns `Ok(Some(()))` when split
/// districts were pushed onto `plan`, or `Ok(None)` to fall back to a
/// single-map refit.
fn try_plan_auto_interior_districts(
    inputs: &Inputs,
    mir: &Mir,
    first: usize,
    plan: &mut Plan,
    fit0: &crate::view_fit::ViewFit,
    current_units: f64,
    cap: AutoDistrictCap,
) -> Result<Option<()>, ConvertError> {
    use map_builder::districts as d;
    if plan.extra_map_budget == 0 {
        return Ok(None);
    }
    let stem = inputs.slice.map_stem();
    let needed = fit0.smallest_units_per_hex;
    let probe_units = needed.ceil().clamp(current_units, 280.0);
    let mut probe_inputs = inputs_at(inputs, probe_units);
    probe_inputs.slice.map_center = Some(fit0.centre_after);
    let mut whole_stairs = Vec::new();
    let (whole, layout) =
        plan_interior_with(&probe_inputs, mir, first, &mut whole_stairs, plan, None)?;
    let whole_frame =
        map_builder::walk::Frame::new(&whole.window, &whole.projection).map_err(stage)?;
    let masks = interior_walk_masks(&whole);
    let samples = d::WalkSamples::from_masks(&whole_frame, &masks);
    if samples.elevations.iter().all(Vec::is_empty) {
        return Ok(None);
    }
    let w = &whole.window;
    let centre = [w.x_west + w.size * 0.5, w.y_north - w.size * 0.5];
    let split_at = |n: usize, units: f64| -> Result<d::SplitPlan, ConvertError> {
        let at = inputs_at(inputs, units);
        let r = at.readability()?;
        let cal = r.map_calibration(&at.calibration);
        let proj = Projection::new(&cal).map_err(stage)?;
        d::plan_split(&d::SplitRequest {
            name: &stem,
            spec: &d::SplitSpec::Auto(n),
            samples: &samples,
            projection: &proj,
            yaw: &whole.yaw,
            centre,
            margin_hexes: d::DEFAULT_MARGIN_HEXES,
            min_share: d::MIN_SHARE,
        })
        .map_err(|e| stage(e.to_string()))
    };
    let hard_max_u = MAX_VIEW_BOX_UNITS_PER_HEX as i32;
    let min_u = (current_units.ceil() as i32).min(hard_max_u);
    let target_max_u = (cap.max_units.floor() as i32).clamp(min_u, hard_max_u);
    let mut caps_to_try = vec![target_max_u];
    if target_max_u < hard_max_u && needed > MAX_VIEW_BOX_UNITS_PER_HEX {
        caps_to_try.push(hard_max_u);
    }
    let max_n = crate::target_b::MAX_DISTRICTS.min(plan.extra_map_budget + 1);
    for max_u in caps_to_try {
        for n in 2..=max_n {
            let Ok(split_cap) = split_at(n, f64::from(max_u)) else {
                continue;
            };
            // Find the smallest integer `units_per_hex` in `min_u..=max_u` where
            // `n` districts fit inside the view border.
            let mut lo = min_u;
            let mut hi = max_u;
            let mut best_u = max_u;
            let mut best_split = split_cap;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                match split_at(n, f64::from(mid)) {
                    Ok(s) => {
                        best_u = mid;
                        best_split = s;
                        hi = mid;
                    }
                    Err(_) => lo = mid + 1,
                }
            }
            // Try `best_u` first; if finer hex discretization clips past
            // `max_clipped`, step up to `best_u + 4` and finally `max_u` before
            // moving to `n + 1`.
            let mut candidates = vec![(best_u, best_split)];
            if best_u < max_u {
                let padded = (best_u + 4).min(max_u);
                if let Ok(s) = split_at(n, f64::from(padded)) {
                    candidates.push((padded, s));
                }
                if padded < max_u
                    && let Ok(s) = split_at(n, f64::from(max_u))
                {
                    candidates.push((max_u, s));
                }
            }
            let mut temp_taken = plan.taken_stems.clone();
            let mut stems = Vec::with_capacity(n);
            stems.push(stem.clone());
            for k in 1..n {
                let next = next_district_stem(&stem, k, &temp_taken);
                if temp_taken.contains(&next) {
                    stems.clear();
                    break;
                }
                temp_taken.insert(next.clone());
                stems.push(next);
            }
            if stems.len() != n {
                continue;
            }
            let entrances = vec![None; n];
            let dx = fit0.extent[1][0] - fit0.extent[0][0];
            let dy = fit0.extent[1][1] - fit0.extent[0][1];
            for (chosen_u, split_plan) in candidates {
                let chosen_units = f64::from(chosen_u);
                let mut district_base = inputs_at(inputs, chosen_units);
                district_base.slice.map_center = Some(fit0.centre_after);
                // Recompute the whole-cell storey layout and stairs at the
                // target district spacing so landing-join and disjoint-merge
                // thresholds reflect `chosen_units`, not the coarser probe.
                let (whole_at, layout_at, stairs_at) = if (chosen_units - probe_units).abs() > 1e-6
                {
                    let mut s = Vec::new();
                    let (w, l) =
                        plan_interior_with(&district_base, mir, first, &mut s, plan, None)?;
                    (Some(w), Some(l), Some(s))
                } else {
                    (None, None, None)
                };
                let use_whole = whole_at.as_ref().unwrap_or(&whole);
                let use_layout = layout_at.as_ref().unwrap_or(&layout);
                let use_stairs = stairs_at.as_deref().unwrap_or(&whole_stairs);
                // Record for each district whether the unsplit cell's full-extent
                // walk masks already had zero walkable adjacency across the cut
                // (void-separated wings).
                let whole_contact: Vec<bool> = (0..n)
                    .map(|k| {
                        let dm = d::district_masks(&whole_frame, &split_plan.split, k);
                        masks.iter().any(|mask| {
                            mask.iter().enumerate().any(|(hi, &walk)| {
                                walk && dm.owner[hi] == Some(k)
                                    && map_builder::walk::neighbours(hi as i32).any(|nb| {
                                        usize::try_from(nb).ok().is_some_and(|ni| {
                                            ni < mask.len()
                                                && mask[ni]
                                                && dm.owner[ni].is_some_and(|other| other != k)
                                        })
                                    })
                            })
                        })
                    })
                    .collect();
                let has_any_cross_stair = use_stairs.iter().any(|s| {
                    let a = split_plan
                        .split
                        .owner_of([f64::from(s.ends[0].point[0]), f64::from(s.ends[0].point[1])]);
                    let b = split_plan
                        .split
                        .owner_of([f64::from(s.ends[1].point[0]), f64::from(s.ends[1].point[1])]);
                    a != b
                });
                let independent_wings = whole_contact.iter().all(|c| !*c) && !has_any_cross_stair;
                let reason = match cap.crowd {
                    Some((count, area, floor_z)) if needed <= MAX_VIEW_BOX_UNITS_PER_HEX => {
                        format!(
                            "needed {needed:.1} units_per_hex > crowded-floor cap {:.0} \
                             ({count} actors on floor z {floor_z:.0}, {area:.0} square units)",
                            cap.max_units
                        )
                    }
                    _ => format!(
                        "needed {needed:.1} units_per_hex > {MAX_VIEW_BOX_UNITS_PER_HEX:.0}"
                    ),
                };
                let header = format!(
                    "interior district split: kept + merged storeys span {dx:.0} by {dy:.0} units \
                     ({reason}); split into {n} districts at units_per_hex {chosen_units:.0}"
                );
                if let Some((runs, stairs, dropped, wings)) = finish_interior_districts(
                    &district_base,
                    mir,
                    first,
                    plan,
                    use_whole,
                    use_layout,
                    use_stairs,
                    &split_plan,
                    &stems,
                    &entrances,
                    Some(header),
                    Some(&whole_contact),
                    independent_wings,
                )? {
                    plan.taken_stems = temp_taken;
                    plan.extra_map_budget = plan.extra_map_budget.saturating_sub(n - 1);
                    if wings.is_empty() {
                        let layout = layout_at.unwrap_or(layout);
                        let split = Some(split_plan.split.clone());
                        queue_further(plan, inputs, layout, stems, split);
                    } else {
                        for (wing, stem) in wings.into_iter().zip(stems) {
                            queue_further(plan, inputs, wing, vec![stem], None);
                        }
                    }
                    plan.maps.extend(runs);
                    plan.stairs.extend(stairs);
                    if let Some(map) = plan.maps.get_mut(first) {
                        map.split_lines.extend(dropped);
                    }
                    return Ok(Some(()));
                }
            }
        }
    }
    Ok(None)
}

fn interior_walk_masks(whole: &MapRun) -> Vec<Vec<bool>> {
    whole
        .runs
        .iter()
        .map(|run| {
            let mut mask = vec![false; 40_000];
            let hexes = run
                .slicer_config
                .landmark_walkers
                .as_ref()
                .unwrap_or(&run.slicer_config.open_hexes);
            for &h in hexes {
                if let Some(m) = usize::try_from(h).ok().and_then(|h| mask.get_mut(h)) {
                    *m = true;
                }
            }
            mask
        })
        .collect()
}

/// Minimum owned walkable hexes required on every district of an automatic
/// interior district split so cuts never shave off tiny void-separated crumbs.
const MIN_AUTO_DISTRICT_WALKERS: usize = 16;

/// The districts' maps, the stairs, the stairs dropped, and per independent
/// wing its own storey layout (its further maps).
type FinishedInteriorDistricts = (
    Vec<MapRun>,
    Vec<map_builder::StairLink>,
    Vec<String>,
    Vec<InteriorLayout>,
);

/// Builds each district `MapRun` of a split interior and assigns stairs across
/// them. When `auto_whole_contact` is `Some` (auto-split), returns `Ok(None)`
/// if any district owns fewer than [`MIN_AUTO_DISTRICT_WALKERS`] walkable
/// hexes, exceeds `DistrictBuild::max_clipped`, or severs walkable ground
/// without creating a seam or cross-district stair (void-separated wings that
/// had zero walkable adjacency in the unsplit cell are allowed).
#[allow(clippy::too_many_arguments)]
fn finish_interior_districts(
    inputs: &Inputs,
    mir: &Mir,
    first: usize,
    plan: &mut Plan,
    whole: &MapRun,
    layout: &InteriorLayout,
    whole_stairs: &[map_builder::StairLink],
    split: &map_builder::districts::SplitPlan,
    stems: &[String],
    entrances: &[Option<[f32; 2]>],
    header: Option<String>,
    auto_whole_contact: Option<&[bool]>,
    independent_wings: bool,
) -> Result<Option<FinishedInteriorDistricts>, ConvertError> {
    use map_builder::districts as d;
    let check_clipped = auto_whole_contact.is_some();
    let stem = inputs.slice.map_stem();
    let mut lines = Vec::new();
    if let Some(h) = header {
        lines.push(h);
    }
    lines.extend(whole.split_lines.iter().cloned());
    lines.extend(split.lines());
    for line in split.lines() {
        eprintln!("districts: {stem}: {line}");
    }
    let exclusive = exclusive_of(mir, &layout.all_references);
    let parent_entrance = whole.interior.as_ref().and_then(|i| i.entrance_near);
    let entrance_owner =
        parent_entrance.and_then(|[x, y]| split.split.owner_of([f64::from(x), f64::from(y)]));
    let parent_elev = usize::from(whole.entrance_elevation.unwrap_or(0));
    let mut built_runs = Vec::with_capacity(split.districts.len());
    let mut indices = Vec::with_capacity(split.districts.len());
    let mut wing_stairs = Vec::new();
    let mut wing_layouts = Vec::new();
    for (k, fitted) in split.districts.iter().enumerate() {
        let mut one = inputs.clone();
        one.slice.map = Some(stems[k].clone());
        one.slice.districts = None;
        one.slice.split = None;
        one.slice.district_margin_hexes = None;
        one.slice.entrance = match entrances[k] {
            Some(p) => Some(p),
            None if entrance_owner == Some(k) => inputs.slice.entrance,
            None => None,
        };
        let index = first + k;
        let district_layout = if independent_wings {
            InteriorDistrictLayout::Wing {
                split: &split.split,
                index: k,
                all_references: &layout.all_references,
            }
        } else {
            InteriorDistrictLayout::Shared(layout)
        };
        let mut local_stairs = Vec::new();
        let (mut run, own_layout) = plan_interior_with(
            &one,
            mir,
            index,
            &mut local_stairs,
            plan,
            Some(&InteriorDistrictInput {
                window: fitted.window,
                layout: district_layout,
            }),
        )?;
        if independent_wings {
            wing_stairs.extend(local_stairs);
            wing_layouts.push(own_layout);
        }
        let d_frame = map_builder::walk::Frame::new(&run.window, &run.projection).map_err(stage)?;
        let d_masks = d::district_masks(&d_frame, &split.split, k);
        let mut build = split.build(k);
        let mut walkable_elevs = Vec::new();
        let mut total_owned = 0usize;
        let mut seam_contact = 0usize;
        for (e, r) in run.runs.iter().enumerate() {
            let walkers = r
                .slicer_config
                .landmark_walkers
                .as_ref()
                .unwrap_or(&r.slicer_config.open_hexes);
            let mut owned = 0usize;
            let mut clipped = 0usize;
            for &h in walkers {
                if let Ok(hi) = usize::try_from(h)
                    && hi < d_masks.owned.len()
                {
                    if d_masks.owned[hi] {
                        owned += 1;
                        if map_builder::walk::neighbours(h).any(|n| {
                            walkers.contains(&n)
                                && usize::try_from(n).ok().is_some_and(|ni| {
                                    ni < d_masks.owner.len()
                                        && d_masks.owner[ni].is_some_and(|other| other != k)
                                })
                        }) {
                            seam_contact += 1;
                        }
                    } else if d_masks.owner[hi] == Some(k) {
                        clipped += 1;
                    }
                }
            }
            if check_clipped && clipped > build.max_clipped {
                return Ok(None);
            }
            if owned > 0 {
                walkable_elevs.push(e);
                total_owned += owned;
            }
        }
        if walkable_elevs.is_empty() {
            return Ok(None);
        }
        if check_clipped && total_owned < MIN_AUTO_DISTRICT_WALKERS {
            return Ok(None);
        }
        if independent_wings && seam_contact > 0 {
            return Ok(None);
        }
        if let Some(whole_contact) = auto_whole_contact
            && seam_contact == 0
        {
            let has_cross_stair = whole_stairs.iter().any(|s| {
                let a = split
                    .split
                    .owner_of([f64::from(s.ends[0].point[0]), f64::from(s.ends[0].point[1])]);
                let b = split
                    .split
                    .owner_of([f64::from(s.ends[1].point[0]), f64::from(s.ends[1].point[1])]);
                (a == Some(k) && b != Some(k)) || (b == Some(k) && a != Some(k))
            });
            // Reject cuts that severed connected ground without producing a
            // seam or stair; allow clean void cuts between already-disconnected
            // wings of the cell (`!whole_contact[k]`).
            if !has_cross_stair && whole_contact.get(k).copied().unwrap_or(true) {
                return Ok(None);
            }
        }
        // Pick an entrance elevation on which this district actually owns
        // walkable ground. For independent void-separated wings, prefer an
        // external teleport door (leading to another cell) over intra-cell
        // self-doors so a wing with no outside entrance defaults to its lowest
        // walkable elevation.
        let own_cell = whole.cells.first().map(|c| &c.form);
        let door_elev = |e: usize| -> bool {
            let owned_door = |r: &mir::Reference| {
                r.teleport.as_ref().is_some_and(|t| {
                    !independent_wings || t.cell.as_ref().is_some_and(|c| Some(&c.form) != own_cell)
                }) && !r.flags.deleted
                    && r.transform.is_finite()
                    && split.split.owner_of([
                        f64::from(r.transform.position[0]),
                        f64::from(r.transform.position[1]),
                    ]) == Some(k)
            };
            if let Some(doors) = &run.runs[e].doors {
                layout
                    .all_references
                    .iter()
                    .any(|r| owned_door(r) && doors.contains(&r.form.to_string()))
            } else {
                layout.all_references.iter().any(owned_door)
            }
        };
        let chosen_elev = if !independent_wings
            && entrance_owner == Some(k)
            && walkable_elevs.contains(&parent_elev)
        {
            parent_elev
        } else if let Some(&e) = walkable_elevs.iter().find(|&&e| door_elev(e)) {
            e
        } else {
            walkable_elevs[0]
        };
        run.entrance_elevation = if run.runs.len() > 1 {
            Some(chosen_elev as u8)
        } else {
            None
        };
        let keep_parent_near = entrances[k].is_some()
            || (entrance_owner == Some(k) && (independent_wings || chosen_elev == parent_elev));
        if !keep_parent_near {
            run.build_options.entrance_near = None;
            for r in &mut run.runs {
                if let Some(interior) = &mut r.interior {
                    interior.entrance_near = None;
                }
            }
        } else if let Some(p) = entrances[k] {
            let turned = run.yaw.apply_xy(p[0], p[1]);
            for (e, r) in run.runs.iter_mut().enumerate() {
                if let Some(interior) = &mut r.interior {
                    interior.entrance_near = (e == chosen_elev).then_some(turned);
                }
            }
        } else if independent_wings && let Some(p) = parent_entrance {
            run.build_options.entrance_near = Some(p);
            for (e, r) in run.runs.iter_mut().enumerate() {
                if let Some(interior) = &mut r.interior {
                    interior.entrance_near = (e == chosen_elev).then_some(p);
                }
            }
        }
        build.exclusive = exclusive.clone();
        run.build_options.district = Some(build);
        run.district = Some(DistrictOf {
            split: split.split.clone(),
            index: k,
            of: split.districts.len(),
            lines: if k == 0 { lines.clone() } else { Vec::new() },
        });
        if k == 0 {
            run.split_lines = lines.clone();
        }
        indices.push(index);
        built_runs.push(run);
    }
    if independent_wings {
        Ok(Some((built_runs, wing_stairs, Vec::new(), wing_layouts)))
    } else {
        let (stairs, dropped) = d::assign_stairs(whole_stairs, &split.split, first, &indices);
        Ok(Some((built_runs, stairs, dropped, Vec::new())))
    }
}

/// The references a district places only where it owns them and never as
/// context: those the placement index lists beyond the builder's own
/// exclusive kinds (quest and script targets, enable parents and
/// children, both ends of a linked reference).
fn exclusive_of(mir: &Mir, references: &[mir::Reference]) -> BTreeSet<String> {
    let referenced = crate::cache::referenced_refs(mir).unwrap_or_default();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for r in references {
        let key = r.form.to_string();
        if referenced.contains(&r.form) {
            out.insert(key.clone());
        }
        if let Some(parent) = &r.enable_parent {
            out.insert(key.clone());
            out.insert(parent.reference.to_string());
        }
        if let Some(linked) = &r.linked_ref {
            out.insert(key);
            out.insert(linked.to_string());
        }
    }
    out
}

// --- The budget split -----------------------------------------------------

/// Shares of `total` in proportion to `weights` by the largest remainder,
/// ties to the earlier; all-zero weights share equally.
pub fn shares(total: usize, weights: &[usize]) -> Vec<usize> {
    if weights.is_empty() {
        return Vec::new();
    }
    let sum: u128 = weights.iter().map(|w| *w as u128).sum();
    if sum == 0 {
        let n = weights.len();
        return (0..n)
            .map(|i| total / n + usize::from(i < total % n))
            .collect();
    }
    let mut out: Vec<usize> = Vec::with_capacity(weights.len());
    let mut rest: Vec<(u128, usize)> = Vec::with_capacity(weights.len());
    for (i, w) in weights.iter().enumerate() {
        let exact = total as u128 * *w as u128;
        out.push((exact / sum) as usize);
        rest.push((exact % sum, i));
    }
    let given: usize = out.iter().sum();
    rest.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, i) in rest.into_iter().take(total - given) {
        out[i] += 1;
    }
    out
}

fn category_use(report: &map_slicer::BudgetReport, category: map_slicer::ArtCategory) -> usize {
    report
        .categories
        .iter()
        .find(|c| c.category == category)
        .map_or(0, |c| c.used)
}

// --- The stage ------------------------------------------------------------

/// The layer's key: the stage's own key for every map's inputs, the
/// layer's file, its stems and order.
fn layer_key(
    inputs: &Inputs,
    layer: &LayerSpec,
    maps: &[LayerMap],
    palette_bytes: &[u8],
    base: &BTreeMap<String, Vec<u8>>,
) -> Result<(String, Vec<(String, String)>), ConvertError> {
    let mut hasher = Sha256::new();
    hasher.update(LAYER_VERSION.as_bytes());
    hasher.update(layer.source.as_bytes());
    hasher.update(format!("start={:?} interiors={}", layer.start, layer.with_interiors).as_bytes());
    if layer.hub {
        // With `MF_HUB_UPPER_LEVELS` the options differ from the file's text.
        hasher.update(format!("hub_options={:?}", layer.hub_options).as_bytes());
    }
    if layer.presence_copies {
        hasher.update(b"presence_copies");
    }
    if inputs.standalone {
        hasher.update(b"standalone");
    }
    let mut per_map = Vec::new();
    for map in maps {
        let one = inputs.for_map(&map.slice);
        let key = map::cache_key(&one, palette_bytes, base)?;
        hasher.update(map.slice.map_stem().as_bytes());
        hasher.update(key.as_bytes());
        if map.hub {
            hasher.update(format!("map_hub={:?}", map.hub_options).as_bytes());
        }
        per_map.push((map.slice.map_stem(), key));
    }
    let key = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((key, per_map))
}

/// Prints the layer's estimate: every map and elevation against its share.
pub fn estimate_layer(inputs: &Inputs, layer: &LayerSpec) -> Result<String, ConvertError> {
    let mir = Mir::open(&inputs.mir_dir()).map_err(stage)?;
    let base = map::base_files(inputs);
    let maps = layer.resolve(inputs, &mir)?;
    let extended_art = !inputs.logic_only
        && maps.iter().any(|m| {
            let for_m = inputs.for_map(&m.slice);
            for_m
                .render_target()
                .is_ok_and(|t| t == crate::target_b::RenderTarget::Backdrop)
                && for_m
                    .backdrop()
                    .is_ok_and(|b| b.is_some_and(|b| b.extended_art))
        });
    let budgets = map::budgets_with(&base, inputs.standalone, extended_art)?;
    let mut plan = plan(
        inputs,
        &mir,
        &maps,
        layer.hub.then_some(&layer.hub_options),
        layer.world.as_deref(),
    )?;
    let assets = map_slicer::MirAssets::new(&mir, 0);
    estimate_runs(&assets, &mut plan, &budgets)?;
    Ok(budget_text(&plan, &budgets))
}

/// Estimates every run and gives each its share of the slicer budget.
fn estimate_runs(
    assets: &dyn map_slicer::Assets,
    plan: &mut Plan,
    budgets: &Budgets,
) -> Result<(), ConvertError> {
    let mut demand: Vec<[usize; 3]> = Vec::new();
    for map in &mut plan.maps {
        for run in &mut map.runs {
            let report = map_slicer::estimate_with(
                assets,
                &run.references,
                &map.window,
                run.slicer_sampler.as_ref().unwrap_or(&map.sampler),
                &map.projection,
                &budgets.slicer,
                &run.slicer_config,
            )
            .map_err(|e| stage(format!("{}: {e}", run.label)))?;
            demand.push([
                category_use(&report, map_slicer::ArtCategory::Walls),
                category_use(&report, map_slicer::ArtCategory::Scenery),
                category_use(&report, map_slicer::ArtCategory::Items),
            ]);
            run.estimate = Some(report);
        }
    }
    let column = |c: usize| demand.iter().map(|d| d[c]).collect::<Vec<usize>>();
    let walls = shares(budgets.slicer.walls, &column(0));
    let scenery = shares(budgets.slicer.scenery, &column(1));
    let items = shares(budgets.slicer.items, &column(2));
    let weights: Vec<usize> = plan
        .maps
        .iter()
        .flat_map(|m| m.runs.iter().map(|r| r.tile_weight))
        .collect();
    // Tiles kept back first: each elevation's lower-level context, and the
    // link cues the builder paints after the terrain (`TileReserve`).
    let reserve = TileReserve::of(plan, budgets.tile_cap);
    let tiles = shares(reserve.terrain, &weights);
    let mut i = 0;
    for map in &mut plan.maps {
        for run in &mut map.runs {
            run.budget = map_slicer::Budget {
                walls: walls[i],
                scenery: scenery[i],
                items: items[i],
            };
            run.tile_cap = tiles[i] + run.context.as_ref().map_or(0, |c| c.tiles);
            i += 1;
        }
    }
    Ok(())
}

/// Floor tiles one link-cue hex costs, measured on Megaton (each cue hex
/// paints parts of about two squares; neighbouring hexes share some).
pub(crate) const CUE_TILES_PER_HEX: f64 = 0.85;
/// Cue hexes per door (its exit grids and the arrival hex beside it) and
/// per stair end (its grids and arrival), as the builder lays them.
pub(crate) const CUE_HEXES_PER_DOOR: usize = 6;
const CUE_HEXES_PER_STAIR_END: usize = 5;

/// What the layer's tile list keeps back from the terrain shares.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct TileReserve {
    /// The terrain's total after the reserves.
    pub(crate) terrain: usize,
    /// Every elevation's lower-level context, together.
    pub(crate) context: usize,
    /// The link cues' estimate (`mark_links`): doors and stair ends of the
    /// maps that mark their links, at [`CUE_TILES_PER_HEX`] per cue hex,
    /// at most `map_builder::marks::DEFAULT_MAX_TILES` a map.
    pub(crate) cues: usize,
    pub(crate) cue_hexes: usize,
}

impl TileReserve {
    fn of(plan: &Plan, cap: usize) -> Self {
        let context: usize = plan
            .maps
            .iter()
            .flat_map(|m| &m.runs)
            .filter_map(|r| r.context.as_ref())
            .map(|c| c.tiles)
            .sum();
        let (mut cues, mut cue_hexes) = (0usize, 0usize);
        for (m, map) in plan.maps.iter().enumerate() {
            if map.build_options.mark_links.is_none() {
                continue;
            }
            let doors = map
                .references
                .iter()
                .filter(|r| r.teleport.is_some() && !r.flags.deleted)
                .count();
            let stair_ends = plan
                .stairs
                .iter()
                .flat_map(|s| &s.ends)
                .filter(|end| end.map == m)
                .count();
            let hexes = doors * CUE_HEXES_PER_DOOR + stair_ends * CUE_HEXES_PER_STAIR_END;
            cue_hexes += hexes;
            cues += ((hexes as f64 * CUE_TILES_PER_HEX).ceil() as usize)
                .min(map_builder::marks::DEFAULT_MAX_TILES);
        }
        // Never more than half the list: the ground needs the rest.
        let cues = cues.min((cap / 2).saturating_sub(context));
        TileReserve {
            terrain: cap.saturating_sub(context + cues),
            context,
            cues,
            cue_hexes,
        }
    }
}

/// The lines of `## FID budget` on the tiles the readability dials keep
/// back (`lower_level_dim`, `mark_links`); nothing when neither is on.
fn write_tile_reserve(text: &mut String, plan: &Plan, budgets: &Budgets) {
    let reserve = TileReserve::of(plan, budgets.tile_cap);
    let with_context: Vec<&Run> = plan
        .maps
        .iter()
        .flat_map(|m| &m.runs)
        .filter(|r| r.context.is_some())
        .collect();
    if with_context.is_empty() && reserve.cues == 0 {
        return;
    }
    if let Some(map) = plan
        .maps
        .iter()
        .find(|m| m.readability.lower_level_dim > 0.0)
    {
        let r = &map.readability;
        let _ = writeln!(
            text,
            "Lower-level context (`lower_level_dim` {}, `lower_level_desaturate` {}, `lower_level_reach` {} hexes, `lower_level_tiles` {}): the picture of the elevation below, a 3 by 3 blur, dimmed and desaturated, baked into this elevation's blank floor squares near its walkable hexes and merged with its own floor by the terrain's greedy merge into the elevation's tile cap (its share plus the context's tiles). Floor tiles only: no wall, scenery or item entry is spent on it.\n",
            r.lower_level_dim, r.lower_level_desaturate, r.lower_level_reach, r.lower_level_tiles
        );
    }
    if !with_context.is_empty() {
        let _ = writeln!(
            text,
            "| map, elevation | context squares (painted) | shift px (storeys, from) | tile cap (context) | tiles | distinct before the merge | squares substituted | mean substitution error |\n|---|---:|---|---:|---:|---:|---:|---:|"
        );
        for run in &with_context {
            let c = run.context.as_ref().expect("filtered");
            let stats = run.ground.as_ref().map(|g| &g.stats);
            let _ = writeln!(
                text,
                "| {} | {} ({}) | {} ({:.2}, {}) | {} ({}) | {} | {} | {} | {:.4} |",
                run.label,
                c.squares.len(),
                c.painted,
                c.shift,
                c.storeys,
                c.from,
                run.tile_cap,
                c.tiles,
                stats.map_or(0, |g| g.tiles_after),
                stats.map_or(0, |g| g.distinct_tiles),
                stats.map_or(0, |g| g.substituted_squares),
                stats.map_or(0.0, |g| g.mean_substitution_error)
            );
        }
        let _ = writeln!(text);
    }
    let _ = writeln!(
        text,
        "Tiles kept back from the terrain shares: {} for lower-level context, {} for link cues (an estimate: {} cue hexes at {} tiles each, at most {} a map); the terrain shares the other {} of {}.",
        reserve.context,
        reserve.cues,
        reserve.cue_hexes,
        CUE_TILES_PER_HEX,
        map_builder::marks::DEFAULT_MAX_TILES,
        reserve.terrain,
        budgets.tile_cap
    );
    for map in &plan.maps {
        for run in map
            .runs
            .iter()
            .filter(|r| r.context.is_none() && r.elevation == 0)
        {
            if let (Some(g), true) = (&run.ground, map.interior.is_none()) {
                let _ = writeln!(
                    text,
                    "- {}: {} tiles of {} distinct ({} squares substituted, mean error {:.4}): what the ground level keeps after the reserve",
                    run.label,
                    g.stats.tiles_after,
                    g.stats.distinct_tiles,
                    g.stats.substituted_squares,
                    g.stats.mean_substitution_error
                );
            }
        }
    }
    let _ = writeln!(text);
}

fn budget_text(plan: &Plan, budgets: &Budgets) -> String {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "| map, elevation | references | demand walls / scenery / items (estimate) | budget walls / scenery / items | tile budget | used walls / scenery / items | tiles |\n|---|---:|---|---|---:|---|---:|"
    );
    let mut used_total = [0usize; 4];
    for map in &plan.maps {
        for run in &map.runs {
            let d = run.estimate.as_ref().map_or([0; 3], |e| {
                [
                    category_use(e, map_slicer::ArtCategory::Walls),
                    category_use(e, map_slicer::ArtCategory::Scenery),
                    category_use(e, map_slicer::ArtCategory::Items),
                ]
            });
            let used = run.sliced.as_ref().map(|s| {
                [
                    category_use(&s.report, map_slicer::ArtCategory::Walls),
                    category_use(&s.report, map_slicer::ArtCategory::Scenery),
                    category_use(&s.report, map_slicer::ArtCategory::Items),
                ]
            });
            let tiles = run.ground.as_ref().map(|g| g.tiles.len());
            if let Some(u) = used {
                for k in 0..3 {
                    used_total[k] += u[k];
                }
            }
            used_total[3] += tiles.unwrap_or(0);
            let _ = writeln!(
                text,
                "| {} ({}) | {} | {} / {} / {} | {} / {} / {} | {} | {} | {} |",
                run.label,
                run.what,
                run.references.len(),
                d[0],
                d[1],
                d[2],
                run.budget.walls,
                run.budget.scenery,
                run.budget.items,
                run.tile_cap,
                used.map_or("-".to_owned(), |u| format!(
                    "{} / {} / {}",
                    u[0], u[1], u[2]
                )),
                tiles.map_or("-".to_owned(), |t| t.to_string())
            );
        }
    }
    let _ = writeln!(
        text,
        "| total | | | {} / {} / {} | {} | {} / {} / {} | {} |",
        budgets.slicer.walls,
        budgets.slicer.scenery,
        budgets.slicer.items,
        budgets.tile_cap,
        used_total[0],
        used_total[1],
        used_total[2],
        used_total[3]
    );
    text
}

/// Points every teleport at the cell its partner door was extracted into.
///
/// A door outside often lives in the worldspace's persistent cell, so the
/// teleport of the door inside names that cell, which no map is built
/// from, while the extract filed the door under the grid cell it stands
/// in. A teleport whose cell no map of the layer is built from, and whose
/// partner door is a reference of a map's cells, is pointed at the cell
/// holding the partner. Returns how many were changed.
fn normalise_teleports(plan: &mut Plan) -> usize {
    let built_from: BTreeSet<String> = plan
        .maps
        .iter()
        .flat_map(|m| m.cells.iter().map(|c| c.form.to_string()))
        .collect();
    let mut holder: BTreeMap<String, mir::CellRef> = BTreeMap::new();
    for map in &plan.maps {
        for cell in &map.cells {
            for r in &cell.references {
                holder
                    .entry(r.form.to_string())
                    .or_insert_with(|| mir::CellRef {
                        form: cell.form.clone(),
                        editor_id: cell.editor_id.clone(),
                        location: cell.location.clone(),
                    });
            }
        }
    }
    let mut changed = 0;
    for map in &mut plan.maps {
        for cell in &mut map.builder_cells {
            for r in &mut cell.references {
                let Some(teleport) = &mut r.teleport else {
                    continue;
                };
                let unresolved = teleport
                    .cell
                    .as_ref()
                    .is_none_or(|c| !built_from.contains(&c.form.to_string()));
                if unresolved && let Some(partner) = holder.get(&teleport.door.to_string()) {
                    teleport.cell = Some(partner.clone());
                    changed += 1;
                }
            }
        }
    }
    changed
}

/// The map each cell is built into (its first), by cell form key.
fn cell_owners(plan: &Plan) -> BTreeMap<String, usize> {
    let mut owners = BTreeMap::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for cell in &map.cells {
            owners.entry(cell.form.to_string()).or_insert(m);
        }
    }
    owners
}

/// Turns every teleport of the layer into the space of the map it leads to
/// (`world_yaw_deg`): a teleport's arrival point and rotation lie in the
/// destination's world, so they take the destination map's turn, whichever
/// map the door stands on. A teleport into a cell no map is built from (a
/// stub) is left as it is. Nothing changes when no map is turned.
fn turn_teleports(plan: &mut Plan) {
    if plan.maps.iter().all(|m| m.yaw.is_identity()) {
        return;
    }
    let owners = cell_owners(plan);
    let yaws: Vec<mir::WorldYaw> = plan.maps.iter().map(|m| m.yaw).collect();
    let turn_of = |form: &mir::FormKey| owners.get(&form.to_string()).map(|m| yaws[*m]);
    for map in &mut plan.maps {
        crate::readability::turn_teleports(&mut map.cells, &mut map.references, &turn_of);
        crate::readability::turn_teleports(&mut map.builder_cells, &mut [], &turn_of);
        for run in &mut map.runs {
            crate::readability::turn_teleports(&mut [], &mut run.references, &turn_of);
        }
    }
}

/// Whether an exterior map's `scene.clip` list should be cleared: districts
/// and whole-world exteriors (`world_exit = true`) can have windows narrower
/// than the default `14,000`-unit square without clipping links owned by a
/// neighbouring exterior window.
fn clear_exterior_clip(district: bool, world_exit: Option<bool>) -> bool {
    district || world_exit == Some(true)
}

/// Refuses a layer whose readability dials leave a link off a map: a
/// teleport door that today's window holds, that the turned or spread-out
/// window does not, and that leads to a cell another map of the layer is
/// built from.
fn check_clips(plan: &Plan) -> Result<(), ConvertError> {
    let owners = cell_owners(plan);
    // A partner door filed in a persistent cell: the map holding it.
    let mut holder: BTreeMap<String, usize> = BTreeMap::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for cell in &map.cells {
            for r in &cell.references {
                holder.entry(r.form.to_string()).or_insert(m);
            }
        }
    }
    for (m, map) in plan.maps.iter().enumerate() {
        if map.build_options.world_exit {
            continue;
        }
        for door in map.clip.doors() {
            let Some(teleport) = door.teleport.as_ref() else {
                continue;
            };
            let to = teleport
                .cell
                .as_ref()
                .and_then(|c| owners.get(&c.form.to_string()))
                .or_else(|| holder.get(&teleport.door.to_string()))
                .copied();
            if let Some(to) = to
                && to != m
            {
                return Err(stage(format!(
                    "{}: door {} links to map {} but falls outside the map: the readability \
                     dials leave a window {} units square (today's {}); raise units_per_hex or \
                     move map_center",
                    map.stem, door.form, plan.maps[to].stem, map.clip.map_side, map.clip.today_side
                )));
            }
        }
    }
    Ok(())
}

/// Drops the placements of teleport doors that belong to another
/// elevation (a door is converted on its own elevation only).
fn demote_doors(run: &mut Run) {
    let Some(doors) = &run.doors else {
        return;
    };
    let teleports: BTreeSet<String> = run
        .references
        .iter()
        .filter(|r| r.teleport.is_some())
        .map(|r| r.form.to_string())
        .collect();
    let before = run.placements.len();
    run.placements
        .retain(|p| !(teleports.contains(&p.reference) && !doors.contains(&p.reference)));
    run.doors_demoted = before - run.placements.len();
}

/// Leaves the layer's `[sim_options]` for the `sim` stage in
/// `<out>/sim-options.toml`, or removes a stale one; on every run, cached
/// or not, so the file always follows the layer file.
///
/// A start map spread to `units_per_hex` other than 70 adds that key (the
/// transpiler converts package radii and `GetDistance` at it), unless the
/// table sets it already; at 70 the file is the table, as before.
fn write_sim_options(
    out: &Path,
    layer: &LayerSpec,
    units_per_hex: Option<f64>,
    per_map: &BTreeMap<String, f64>,
) -> Result<(), ConvertError> {
    let path = out.join(SIM_OPTIONS_FILE);
    let mut options = layer.sim_options.clone();
    if let Some(units) = units_per_hex {
        options
            .get_or_insert_with(toml::Table::new)
            .entry("units_per_hex")
            .or_insert(toml::Value::Float(units));
    }
    if !per_map.is_empty() {
        let table: toml::Table = per_map
            .iter()
            .map(|(k, v)| (k.clone(), toml::Value::Float(*v)))
            .collect();
        options
            .get_or_insert_with(toml::Table::new)
            .entry("units_per_hex_maps")
            .or_insert(toml::Value::Table(table));
    }
    match &options {
        Some(table) => {
            std::fs::create_dir_all(out).map_err(io(out))?;
            let text = toml::to_string(table).map_err(|e| ConvertError::Slice {
                name: layer.name.clone(),
                reason: format!("sim_options: {e}"),
            })?;
            std::fs::write(&path, text).map_err(io(&path))
        }
        None if path.is_file() => std::fs::remove_file(&path).map_err(io(&path)),
        None => Ok(()),
    }
}

/// A whole-world layer's planned runs with no walkable hex (the builder's
/// own walk rule, `MapRun::runs[..].open.walkers`) are left out: the kept
/// elevations of a map are renumbered from 0 (its entrance, the stairs'
/// landings and the lower contexts follow; a stair to a dropped elevation
/// goes), and a map with none is not built (a door into it becomes a stub;
/// the world's areas lose that entrance). Lines for the report.
fn prune_unwalkable(plan: &mut Plan) -> Result<Vec<String>, ConvertError> {
    let mut lines = Vec::new();
    let mut gone: Vec<usize> = Vec::new();
    for m in 0..plan.maps.len() {
        let kept: Vec<usize> = (0..plan.maps[m].runs.len())
            .filter(|&e| plan.maps[m].runs[e].open.walkers > 0)
            .collect();
        if kept.len() == plan.maps[m].runs.len() {
            continue;
        }
        if kept.is_empty() {
            lines.push(format!(
                "map {}: no elevation has a walkable hex; not built",
                plan.maps[m].stem
            ));
            gone.push(m);
            continue;
        }
        let new_of = |old: usize| kept.iter().position(|k| *k == old);
        let map = &mut plan.maps[m];
        let old_runs = std::mem::take(&mut map.runs);
        let mut dropped = Vec::new();
        for (old, mut run) in old_runs.into_iter().enumerate() {
            let Some(new) = new_of(old) else {
                dropped.push(format!("{} ({})", run.label, run.what));
                continue;
            };
            run.label = run
                .label
                .replace(&format!("elevation {old}"), &format!("elevation {new}"));
            run.elevation = new as u8;
            run.context = run.context.take().and_then(|mut c| {
                c.source = new_of(c.source)?;
                Some(c)
            });
            map.runs.push(run);
        }
        map.entrance_elevation = map
            .entrance_elevation
            .map(|e| new_of(usize::from(e)).unwrap_or(0) as u8);
        lines.push(format!(
            "map {}: elevations with no walkable hex not built: {}",
            map.stem,
            dropped.join("; ")
        ));
        plan.stairs.retain(|stair| {
            stair
                .ends
                .iter()
                .all(|end| end.map != m || new_of(usize::from(end.elevation)).is_some())
        });
        for stair in &mut plan.stairs {
            for end in &mut stair.ends {
                if end.map == m
                    && let Some(new) = new_of(usize::from(end.elevation))
                {
                    end.elevation = new as u8;
                }
            }
        }
    }
    if gone.first() == Some(&0) {
        return Err(stage(format!(
            "the start map {} has no walkable hex",
            plan.maps[0].stem
        )));
    }
    for &m in gone.iter().rev() {
        plan.maps.remove(m);
        plan.stairs
            .retain(|stair| stair.ends.iter().all(|end| end.map != m));
        for stair in &mut plan.stairs {
            for end in &mut stair.ends {
                if end.map > m {
                    end.map -= 1;
                }
            }
        }
    }
    Ok(lines)
}

/// Builds the layer's maps and writes the layer (module notes).
pub fn map_layer(inputs: &Inputs, layer: &LayerSpec) -> Result<MapSummary, ConvertError> {
    let started = std::time::Instant::now();
    crate::map::check_output_dir(&inputs.out)?;
    let mir = Mir::open(&inputs.mir_dir()).map_err(stage)?;
    let palette_bytes = inputs.f2_file("color.pal")?;
    let palette = inputs.palette()?;
    let palette_map = PaletteMap::try_new(&palette).map_err(stage)?;
    let base = map::base_files(inputs);
    let maps = layer.resolve(inputs, &mir)?;

    let mod_dir = inputs.mod_dir();
    let start_units = maps
        .first()
        .map(|m| inputs.for_map(&m.slice).readability())
        .transpose()?
        .map(|r| r.units_per_hex)
        .filter(|u| *u != crate::readability::Readability::default().units_per_hex);
    // A layer of the backdrop target spreads each map its own way (the
    // focus fit): its sim options are written once the plan has the
    // spacings (below); a cached build keeps the file it wrote.
    let any_backdrop = maps.iter().any(|m| {
        inputs
            .for_map(&m.slice)
            .render_target()
            .is_ok_and(|t| t == crate::target_b::RenderTarget::Backdrop)
    });
    if !any_backdrop {
        write_sim_options(&inputs.out, layer, start_units, &BTreeMap::new())?;
    }
    let (key, per_map_keys) = layer_key(inputs, layer, &maps, &palette_bytes, &base)?;
    // A logic-only build's keys carry its tag: neither kind of build ever
    // takes the other's output for its own (`crate::logic_only`).
    let logic_only = inputs.logic_only;
    let (key, per_map_keys) = if logic_only {
        let tag = crate::logic_only::KEY_TAG;
        (
            format!("{tag} {key}"),
            per_map_keys
                .into_iter()
                .map(|(stem, k)| (stem, format!("{tag} {k}")))
                .collect(),
        )
    } else {
        (key, per_map_keys)
    };
    let cache_dir = inputs.out.join("cache");
    let key_path = cache_dir.join("map.key");
    let summary_path = cache_dir.join("map.summary");
    let features_path = inputs.out.join(map::FEATURES_FILE);
    if mod_dir.join("vault-mod.toml").is_file()
        && features_path.is_file()
        && crate::placements::is_current(&inputs.out)
        && std::fs::read_to_string(&key_path).is_ok_and(|stored| stored == key)
        && let Ok(text) = std::fs::read_to_string(&summary_path)
        && let Some(summary) = MapSummary::from_cache(&text)
    {
        return Ok(MapSummary {
            reused: true,
            ..summary
        });
    }

    let extended_art = !logic_only
        && maps.iter().any(|m| {
            let for_m = inputs.for_map(&m.slice);
            for_m
                .render_target()
                .is_ok_and(|t| t == crate::target_b::RenderTarget::Backdrop)
                && for_m
                    .backdrop()
                    .is_ok_and(|b| b.is_some_and(|b| b.extended_art))
        });
    let budgets = map::budgets_with(&base, inputs.standalone, extended_art)?;
    // Every mesh is read and every texture decoded once for the estimate
    // and all the slicer runs (`crate::cache::SharedAssets`).
    let assets = crate::cache::SharedAssets::new(
        &mir,
        map_slicer::SlicerConfig::default().texture_cache_bytes,
    );
    let plan_time = crate::timings::span("plan the layer");
    let mut plan = plan(
        inputs,
        &mir,
        &maps,
        layer.hub.then_some(&layer.hub_options),
        layer.world.as_deref(),
    )?;
    // A whole-world layer: an elevation nothing can stand on is not built,
    // nor a map with none (`prune_unwalkable`); other layers as before.
    let world_pruned = if layer.world.is_some() {
        prune_unwalkable(&mut plan)?
    } else {
        Vec::new()
    };
    let default_units = crate::readability::Readability::default().units_per_hex;
    if any_backdrop {
        let per_map: BTreeMap<String, f64> = plan
            .maps
            .iter()
            .map(|m| (m.stem.clone(), m.readability.units_per_hex))
            .collect();
        let start = plan
            .maps
            .first()
            .map(|m| m.readability.units_per_hex)
            .filter(|u| *u != default_units);
        write_sim_options(&inputs.out, layer, start, &per_map)?;
    } else {
        let per_map: BTreeMap<String, f64> = plan
            .maps
            .iter()
            .filter(|m| m.readability.units_per_hex != default_units)
            .map(|m| (m.stem.clone(), m.readability.units_per_hex))
            .collect();
        if !per_map.is_empty() {
            let start = plan
                .maps
                .first()
                .map(|m| m.readability.units_per_hex)
                .filter(|u| *u != default_units);
            write_sim_options(&inputs.out, layer, start, &per_map)?;
        }
    }
    let redirected = normalise_teleports(&mut plan);
    check_clips(&plan)?;
    turn_teleports(&mut plan);
    drop(plan_time);
    if logic_only {
        // No art is made to share out: every run may use the whole list
        // for its few placeholder entries.
        for run in plan.maps.iter_mut().flat_map(|m| m.runs.iter_mut()) {
            run.budget = budgets.slicer;
        }
    } else {
        let estimate_time = crate::timings::span("estimate");
        estimate_runs(&assets, &mut plan, &budgets)?;
        drop(estimate_time);
    }

    // Slice every run in order, passing on what each leaves unused. One
    // renderer per calibration the maps project with (`units_per_hex`):
    // the run's own unless a map's dials change it.
    let mut renderers: BTreeMap<String, Box<dyn foundry_render::Renderer>> = BTreeMap::new();
    // Renders and grounds come from the content-hash store when their
    // inputs are unchanged (`crate::cache`).
    let store = crate::cache::Store::open(&inputs.store_dir());
    let texture_id = |path: &str| mir.texture_hash(path).map(str::to_owned);
    let manifest_digest = map::manifest_digest(inputs)?;
    // Interiors first, then the levels above an exterior's ground, its
    // ground level last: estimates of a room overcount what its cut
    // leaves, so what the rooms leave over goes to the ground level, whose
    // budget ladder works best.
    let mut slice_order: Vec<(u8, usize, usize)> = Vec::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for (r, run) in map.runs.iter().enumerate() {
            let rank = match (map.interior.is_some(), run.elevation) {
                (true, _) => 0,
                (false, e) if e > 0 => 1,
                _ => 2,
            };
            slice_order.push((rank, m, r));
        }
    }
    slice_order.sort();
    let mut carry = [0usize; 3];
    for (_, m, r) in slice_order {
        let map = &mut plan.maps[m];
        {
            let run = &mut map.runs[r];
            run.budget.walls += carry[0];
            run.budget.scenery += carry[1];
            run.budget.items += carry[2];
            let _t = crate::timings::span(format!("slice {}", run.label));
            let sliced = if logic_only {
                // The objects alone, through the stub renderer
                // (`crate::logic_only`): their hexes, no art. A hidden one
                // is an object whatever its kind.
                let objects: BTreeSet<String> = map
                    .build_options
                    .interactive
                    .union(&map.build_options.hidden)
                    .cloned()
                    .collect();
                crate::logic_only::slice_run(
                    &assets,
                    &run.references,
                    &objects,
                    &map.window,
                    run.slicer_sampler.as_ref().unwrap_or(&map.sampler),
                    &map.projection,
                    &palette_map,
                    &run.budget,
                    &run.slicer_config,
                )
                .map_err(|e| stage(format!("{}: {e}", run.label)))?
            } else {
                let calibration_toml = map.calibration.to_toml().map_err(stage)?;
                if !renderers.contains_key(&calibration_toml) {
                    let renderer = foundry_render::renderer(inputs.backend, &map.calibration)
                        .map_err(stage)?;
                    renderers.insert(calibration_toml.clone(), renderer);
                }
                let renderer = renderers
                    .get_mut(&calibration_toml)
                    .expect("a renderer for every calibration");
                let mut cached = crate::cache::CachedRenderer::new(
                    renderer.as_mut(),
                    &calibration_toml,
                    &store,
                    &texture_id,
                );
                let sliced = map_slicer::slice_with(
                    &assets,
                    &run.references,
                    &map.window,
                    run.slicer_sampler.as_ref().unwrap_or(&map.sampler),
                    &map.projection,
                    &mut cached,
                    &palette_map,
                    &run.budget,
                    &run.slicer_config,
                )
                .map_err(|e| stage(format!("{}: {e}", run.label)))?;
                cached.note("renderer");
                sliced
            };
            let used = [
                category_use(&sliced.report, map_slicer::ArtCategory::Walls),
                category_use(&sliced.report, map_slicer::ArtCategory::Scenery),
                category_use(&sliced.report, map_slicer::ArtCategory::Items),
            ];
            carry = [
                run.budget.walls.saturating_sub(used[0]),
                run.budget.scenery.saturating_sub(used[1]),
                run.budget.items.saturating_sub(used[2]),
            ];
            run.art = sliced
                .art
                .iter()
                .map(|a| map_builder::ArtImage {
                    category: map::slicer_category(a.category),
                    width: a.width,
                    height: a.height,
                    pixels: a.pixels.clone(),
                    shift: a.shift,
                    source: a.source.clone(),
                })
                .collect();
            run.placements = sliced
                .placements
                .iter()
                .map(|p| map_builder::Placement {
                    art: p.art,
                    hex: p.hex,
                    displacement: p.displacement,
                    role: map::slicer_role(p.role),
                    reference: p.reference.clone(),
                    blocking: p.blocking,
                })
                .collect();
            demote_doors(run);
            run.sliced = Some(sliced);
        }
    }
    // A hub pocket's context run (the level below, for the composer's
    // dimmed `lower` only): sliced with its pocket's budget, nothing
    // passed on. A logic-only build draws no context.
    for map in plan.maps.iter_mut().filter(|_| !logic_only) {
        let budget = map.runs.first().map(|r| r.budget);
        let Some(run) = map.context_run.as_deref_mut() else {
            continue;
        };
        if let Some(budget) = budget {
            run.budget = budget;
        }
        let _t = crate::timings::span(format!("slice {}", run.label));
        let calibration_toml = map.calibration.to_toml().map_err(stage)?;
        if !renderers.contains_key(&calibration_toml) {
            let renderer =
                foundry_render::renderer(inputs.backend, &map.calibration).map_err(stage)?;
            renderers.insert(calibration_toml.clone(), renderer);
        }
        let renderer = renderers
            .get_mut(&calibration_toml)
            .expect("a renderer for every calibration");
        let mut cached = crate::cache::CachedRenderer::new(
            renderer.as_mut(),
            &calibration_toml,
            &store,
            &texture_id,
        );
        let sliced = map_slicer::slice_with(
            &assets,
            &run.references,
            &map.window,
            run.slicer_sampler.as_ref().unwrap_or(&map.sampler),
            &map.projection,
            &mut cached,
            &palette_map,
            &run.budget,
            &run.slicer_config,
        )
        .map_err(|e| stage(format!("{}: {e}", run.label)))?;
        cached.note("renderer");
        run.sliced = Some(sliced);
    }

    // Ground: smallest tile demand first, each passing on what it leaves.
    // An elevation with lower-level context waits for the elevation its
    // picture is of, and comes right after it.
    let mut sorted: Vec<(usize, usize, usize)> = Vec::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for (r, run) in map.runs.iter().enumerate() {
            sorted.push((run.tile_weight, m, r));
        }
    }
    sorted.sort();
    let mut order: Vec<(usize, usize)> = Vec::new();
    let mut waiting: Vec<(usize, usize)> = Vec::new();
    for (_, m, r) in sorted {
        let source = plan.maps[m].runs[r].context.as_ref().map(|c| c.source);
        if source.is_some_and(|s| !order.contains(&(m, s))) {
            waiting.push((m, r));
            continue;
        }
        order.push((m, r));
        while let Some(i) = waiting.iter().position(|&(wm, wr)| {
            plan.maps[wm].runs[wr]
                .context
                .as_ref()
                .is_some_and(|c| order.contains(&(wm, c.source)))
        }) {
            order.push(waiting.remove(i));
        }
    }
    order.extend(waiting);
    let palette_rgb: [[u8; 3]; 256] = {
        let rgba = palette.rgba8();
        std::array::from_fn(|i| [rgba[i][0], rgba[i][1], rgba[i][2]])
    };
    let mut tile_carry = 0usize;
    // Under-floor tiles (contracts 12.4, "Under-floor tiles"): one budget
    // for the layer, the option capped by what the tile list has free less
    // the reserve and the Target A ground tiles, split over the painted
    // runs by their fade pixels; what a run leaves passes on.
    let under = under_floor_budget(&plan, &order, budgets.tile_cap);
    let mut under_carry = 0usize;
    for (m, r) in order {
        if logic_only {
            // No ground: every square is the blank tile.
            let run = &mut plan.maps[m].runs[r];
            run.tile_cap = 0;
            run.squares = vec![map_builder::BLANK_SQUARE; 10_000];
            continue;
        }
        if plan.maps[m].backdrop.is_some() {
            // Target B: the ground is one image under the painted
            // statics (no tile library; every square is the blank tile).
            let map = &mut plan.maps[m];
            let mut image = ground_image(inputs, &mir, &palette_map, map, r)?;
            if map.hub.as_ref().is_some_and(|h| h.level.is_some())
                && matches!(map.runs[r].terrain, Terrain::Land)
            {
                fill_beyond_land(&mut image, &palette_map);
            }
            // With `under_floor` and no under-floor plane: real floor tiles
            // under the fade pixels, from what the layer's tile list still
            // has for this run.
            let cap = under.shares.get(&(m, r)).copied().unwrap_or(0) + under_carry;
            under_carry = cap;
            let wants = map.backdrop.as_ref().is_some_and(|b| b.fade_floor_tiles()) && cap > 0;
            if wants
                && let Some(statics) = map.runs[r]
                    .sliced
                    .as_ref()
                    .and_then(|s| s.backdrop.as_ref())
            {
                let keep = match &map.district {
                    Some(d) => {
                        let frame = map_builder::walk::Frame::new(&map.window, &map.projection)
                            .map_err(stage)?;
                        Some(
                            map_builder::districts::district_masks(&frame, &d.split, d.index)
                                .context,
                        )
                    }
                    None => None,
                };
                let _t = crate::timings::span(format!("fade floor {}", map.runs[r].label));
                if let Some((under, report)) = crate::backdrop_stage::fade_floor(
                    Some(&image),
                    statics,
                    &palette_map,
                    cap,
                    inputs.jobs,
                    keep.as_deref(),
                )
                .map_err(|e| stage(format!("{}: {e}", map.runs[r].label)))?
                {
                    under_carry = cap.saturating_sub(report.tiles_used);
                    map.runs[r].under_floor = Some(under);
                    map.runs[r].fade_floor = Some(report);
                }
            }
            map.runs[r].tile_cap = cap;
            map.runs[r].ground_image = Some(image);
            map.runs[r].squares = vec![map_builder::BLANK_SQUARE; 10_000];
            continue;
        }
        // The lower-level context: the picture of the elevation below, as
        // the engine draws it, dimmed, under this elevation's own floor.
        let context: Vec<map_builder::context::ContextSquare> =
            match plan.maps[m].runs[r].context.as_ref() {
                None => Vec::new(),
                Some(plan_c) => {
                    let map = &plan.maps[m];
                    let source = &map.runs[plan_c.source];
                    let ground = source.ground.as_ref().ok_or_else(|| {
                        stage(format!(
                            "{}: the context's elevation has no ground yet",
                            map.runs[r].label
                        ))
                    })?;
                    let (pixels, width, height) =
                        map::compose_preview(ground, source.sliced.as_ref().expect("sliced above"));
                    let (origin, _, _) = map_terrain::Ground::bounds();
                    let dials = &map.readability;
                    map_builder::context::paint(
                        &map_builder::context::Composite {
                            pixels: &pixels,
                            origin,
                            width,
                            height,
                            palette: &palette_rgb,
                        },
                        &plan_c.squares,
                        &map_builder::context::ContextLook {
                            dim: dials.lower_level_dim,
                            desaturate: dials.lower_level_desaturate,
                            shift: plan_c.shift,
                        },
                    )
                }
            };
        let map = &mut plan.maps[m];
        let run = &mut map.runs[r];
        run.tile_cap += tile_carry;
        if let Some(c) = run.context.as_mut() {
            c.painted = context.len();
            c.pixels = context.iter().map(|s| s.drawn).sum();
        }
        let sliced = run.sliced.as_ref().expect("sliced above");
        // The context first: the elevation's own floor is drawn over it.
        let overlays: Vec<map_terrain::Overlay<'_>> = context
            .iter()
            .map(|c| map_terrain::Overlay {
                origin: c.origin,
                width: 80,
                height: 36,
                rgba: &c.rgba,
            })
            .chain(sliced.overlays.iter().map(|o| map_terrain::Overlay {
                origin: o.origin,
                width: o.width,
                height: o.height,
                rgba: &o.rgba,
            }))
            .collect();
        let blank = matches!(run.terrain, Terrain::Blank(_));
        let _t = crate::timings::span(format!("terrain {}", run.label));
        let options = map_terrain::TerrainOptions {
            library_cap: run.tile_cap.max(1),
            library_method: if inputs.standalone {
                map_terrain::LibraryMethod::GreedyMerge
            } else {
                map_terrain::TerrainOptions::default().library_method
            },
            jobs: inputs.jobs,
            texture_lod_bias: map::GROUND_LOD_BIAS,
            blank_without_land: blank,
            tone: map::terrain_tone(
                &map.inputs.slice,
                &run.slicer_config,
                map.readability.ground_calm,
            ),
            vertex_color_floor: map.inputs.slice.vertex_color_floor.unwrap_or(0.0),
            ..map_terrain::TerrainOptions::default()
        };
        let flat;
        let sampler = match run.terrain {
            Terrain::Blank(z) => {
                flat = GroundSampler::flat(z);
                &flat
            }
            Terrain::Land => &map.sampler,
        };
        let calibration_toml = map.calibration.to_toml().map_err(stage)?;
        let key = crate::cache::GroundKey {
            land: matches!(run.terrain, Terrain::Land)
                .then_some((manifest_digest.as_str(), map.worldspace.as_str())),
            window: &map.window,
            sampler,
            projection: &map.projection,
            calibration: &calibration_toml,
            palette: &palette_bytes,
            overlays: &overlays,
            options: &options,
        };
        let (ground, reused) = crate::cache::cached_ground(&store, &key, || match run.terrain {
            Terrain::Blank(_) => map_terrain::build_ground_from(
                &map_terrain::MemoryLand::default(),
                &map.window,
                sampler,
                &map.projection,
                &map.calibration,
                &palette_map,
                &overlays,
                &options,
            ),
            Terrain::Land => map_terrain::build_ground(
                &mir,
                &map.worldspace,
                &map.window,
                sampler,
                &map.projection,
                &map.calibration,
                &palette_map,
                &overlays,
                &options,
            ),
        })
        .map_err(|e| stage(format!("{}: {e}", run.label)))?;
        if reused {
            crate::timings::note("ground reused");
        }
        tile_carry = run.tile_cap.saturating_sub(ground.tiles.len());
        run.squares = ground
            .squares
            .iter()
            .enumerate()
            .map(|(q, tile)| {
                if ground.is_blank(q) {
                    map_builder::BLANK_SQUARE
                } else {
                    *tile
                }
            })
            .collect();
        run.ground = Some(ground);
    }

    // A hub of pockets: ladders up to the perches its pockets hold, and
    // people moved under the perches none reaches (contracts 12.6,
    // "Joins"). Option 2 has one pocket and no ladders.
    for hub_idx in 0..plan.hubs.len() {
        if plan.hubs[hub_idx].options.upper_levels == hub::UpperLevels::Pockets {
            let joins = hub::joins(&plan, hub_idx)?;
            plan.stairs.extend(joins.stairs);
            hub::apply_moves(&mut plan, hub_idx, &joins.moved);
            plan.hubs[hub_idx].lines.extend(joins.notes);
            plan.hubs[hub_idx].reached = joins.reached;
        }
    }

    // A hub pocket's context run: its ground image (none when logic-only).
    for map in plan.maps.iter_mut().filter(|_| !logic_only) {
        let image = match map.context_run.as_deref() {
            Some(run) if map.backdrop.is_some() => {
                let mut image = ground_image_of(inputs, &mir, &palette_map, map, run, true)?;
                fill_beyond_land(&mut image, &palette_map);
                Some(image)
            }
            _ => None,
        };
        if let (Some(run), Some(image)) = (map.context_run.as_deref_mut(), image) {
            run.ground_image = Some(image);
        }
    }

    // People: one set of sprite sets for the layer.
    let people_time = crate::timings::span("people and catalogue");
    let mut sets: BTreeMap<String, usize> = BTreeMap::new();
    let mut critter_art: Vec<map_builder::CritterArt> = Vec::new();
    let critter_records = mir.records().ok();
    if layer.world.is_some()
        && let Some(records) = critter_records.as_ref()
    {
        add_edge_people(records, &mut plan.maps)?;
    }
    for map in &mut plan.maps {
        // Target B and rendered whole-world maps place creatures too
        // (contracts 12.4, "Creatures"): every creature reference with a
        // rendered set, as a fighter. `--logic-only` places all of them,
        // with the same figures (contracts 14.58).
        let mut creatures = BTreeMap::new();
        let drawn = map.backdrop.is_some() || (plan.world && !logic_only);
        let sink = (drawn || logic_only).then_some(map::CreatureSink {
            mir: &mir,
            drawn,
            creatures: &mut creatures,
        });
        let (mut critters, skipped) = map::critter_inputs_into(
            &map.inputs,
            &map.cells,
            &map.references,
            &mut sets,
            &mut critter_art,
            sink,
            critter_records.as_ref(),
        )?;
        creatures.retain(|k, _| critters.iter().any(|c| &c.reference == k));
        map.build_options.creatures = creatures;
        // A district places the people standing in its own region.
        if let Some(d) = &map.district {
            let owner_of: BTreeMap<String, Option<usize>> = map
                .references
                .iter()
                .map(|r| {
                    let [x, y, _] = r.transform.position;
                    (
                        r.form.to_string(),
                        d.split.owner_of([f64::from(x), f64::from(y)]),
                    )
                })
                .collect();
            critters.retain(|c| owner_of.get(&c.reference) == Some(&Some(d.index)));
        }
        // A hub pocket places the people its level owns.
        if let Some(h) = &map.hub {
            critters.retain(|c| h.owns(&c.reference));
        }
        if let Some([lo, hi]) = map.critter_band {
            let z_of: BTreeMap<String, f32> = map
                .references
                .iter()
                .map(|r| (r.form.to_string(), r.transform.position[2]))
                .collect();
            critters.retain(|c| z_of.get(&c.reference).is_some_and(|z| *z >= lo && *z <= hi));
        }
        map.critters = critters;
        map.people_skipped.extend(skipped);
    }
    // Where everybody belongs, before the copies: map and area, for the
    // level rules (contracts 14.59).
    let area_names = layer
        .world
        .as_deref()
        .map(crate::world::map_areas)
        .unwrap_or_default();
    let mut homes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for map in &plan.maps {
        for critter in &map.critters {
            homes.entry(critter.reference.clone()).or_insert_with(|| {
                let area = area_names.get(&map.stem).cloned();
                std::iter::once(map.stem.clone()).chain(area).collect()
            });
        }
    }
    // Hidden copies of named actors on the maps their packages lead to.
    let mut presence_notes = if layer.presence_copies {
        add_presence_copies(
            inputs,
            &mir,
            &mut plan,
            &mut sets,
            &mut critter_art,
            layer.world.as_deref(),
        )?
    } else {
        Vec::new()
    };
    if layer.presence_copies {
        presence_notes.extend(add_follower_copies(&mir, &mut plan)?);
    }

    // Those nobody placed and scripts make.
    let mut made: Vec<MadePerson> = Vec::new();
    if layer.world.is_some()
        && let Some(records) = critter_records.as_ref()
    {
        let (people, notes) = made_people(
            &mir,
            records,
            &plan,
            &mut sets,
            &mut critter_art,
            logic_only,
        )?;
        presence_notes.extend(notes);
        for one in &people {
            let stem = &plan.maps[one.map].stem;
            let places = std::iter::once(stem).chain(area_names.get(stem));
            homes.insert(one.critter.reference.clone(), places.cloned().collect());
        }
        made = people;
    }
    let mut chests: Vec<MadeChest> = Vec::new();
    if layer.world.is_some()
        && let Some(records) = critter_records.as_ref()
    {
        let (found, notes) = made_chests(records, &plan)?;
        presence_notes.extend(notes);
        chests = found;
    }
    let stand_ins: BTreeMap<String, mir::FormKey> = made
        .iter()
        .map(|one| (one.critter.reference.clone(), one.near.clone()))
        .collect();

    // Loot: one catalogue over every map's references and placements.
    let catalogue = if inputs.loot_on() {
        let rebalance = inputs.rebalance()?;
        let mut references: Vec<mir::Reference> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut art: Vec<map_slicer::ArtImage> = Vec::new();
        let mut placements: Vec<map_slicer::Placement> = Vec::new();
        let mut critters: Vec<map_builder::CritterPlacement> = Vec::new();
        for map in &plan.maps {
            for r in &map.references {
                if seen.insert(r.form.to_string()) {
                    references.push(r.clone());
                }
            }
            for run in &map.runs {
                let sliced = run.sliced.as_ref().expect("sliced above");
                let offset = art.len();
                art.extend(sliced.art.iter().cloned());
                placements.extend(sliced.placements.iter().map(|p| map_slicer::Placement {
                    art: p.art + offset,
                    ..p.clone()
                }));
            }
            // Hidden people too: one a script enables later carries its
            // kit, side and inventory (a quest item a condition counts).
            critters.extend(map.critters.iter().cloned());
        }
        for one in &made {
            references.push(one.reference.clone());
            critters.push(one.critter.clone());
        }
        // As if it stood where the one it looks like stands.
        for one in &chests {
            let like = one.like.form.to_string();
            let like = placements.iter().find(|p| p.reference == like);
            let own = like.map(|p| map_slicer::Placement {
                reference: one.reference.form.to_string(),
                ..p.clone()
            });
            references.push(one.reference.clone());
            placements.extend(own);
        }
        let built = crate::catalogue::build(&crate::catalogue::CatalogueInput {
            stand_ins: &stand_ins,
            homes: &homes,
            by_confidence: layer.world.is_some(),
            inputs,
            mir: &mir,
            rebalance: &rebalance,
            references: &references,
            art: &art,
            placements: &placements,
            critters: &critters,
            base: &base,
            palette_map: &palette_map,
            palette_bytes: &palette_bytes,
        })?;
        Some(built)
    } else {
        None
    };

    drop(people_time);
    // Protected hexes and footprints, per map over its elevations.
    for map in &mut plan.maps {
        let mut protected: BTreeSet<i32> = BTreeSet::new();
        let mut footprints = BTreeMap::new();
        for run in &map.runs {
            let sliced = run.sliced.as_ref().expect("sliced above");
            protected.extend(map::run_hexes(&sliced.placements));
            if map.footprints_on {
                footprints.extend(sliced.footprints.clone());
            }
        }
        map.build_options.protected_hexes = protected.into_iter().collect();
        if map.footprints_on {
            map.build_options.footprints = footprints;
        }
        if map.inputs.enable_groups_on() {
            let records = mir.records().ok();
            let members = map::group_members_with_records(
                map.cells.iter().flat_map(|cell| cell.references.iter()),
                records.as_ref(),
            );
            map.build_options.closers =
                crate::closers::of(&mir, &map.references, &members, &map.build_options.hidden)?;
        }
    }

    let layer_name = if logic_only {
        format!(
            "Mojave Foundry: {}{}",
            layer.name,
            crate::logic_only::NAME_SUFFIX
        )
    } else {
        format!("Mojave Foundry: {}", layer.name)
    };
    let layer_options = map_builder::LayerOptions {
        standalone: inputs.standalone,
        catalogue: catalogue
            .as_ref()
            .map(|c| std::sync::Arc::new(c.catalogue.clone())),
        close_unreached: layer.close_unreached,
        // With any readability dial set, stairs into dead-end pockets go
        // (a turned or spread-out town breaks decks into such pockets).
        // A hub's ladders lead to perches, small by nature: none is pruned.
        prune_dead_end_stairs: plan.hubs.is_empty()
            && plan.maps.iter().any(|m| !m.readability.is_default()),
        // The layer's under-floor budget (`under_floor_budget`) is already
        // split over the runs; the writer's cap is the option, its nearest-
        // tile merge by display colour.
        under_floor_tile_cap: under.option,
        under_floor_palette: Some(std::sync::Arc::new(palette_rgb)),
        // A logic-only build's object ids never meet the engine's own
        // (`crate::logic_only::OBJECT_ID_BASE`).
        object_id_base: logic_only.then_some(crate::logic_only::OBJECT_ID_BASE),
        // A whole-world layer: every arrival inside the engine's view
        // border when one can be (other layers as before).
        arrivals_in_view: layer.world.is_some(),
        extended_art,
        chests: chests
            .iter()
            .map(|one| map_builder::Chest {
                reference: one.reference.form.to_string(),
                like: one.like.form.to_string(),
            })
            .collect(),
        moulds: made
            .iter()
            .map(|one| map_builder::Mould {
                critter: one.critter.clone(),
                creature: one.creature.clone(),
                talk: one.reference.kind == mir::RefKind::Npc,
            })
            .collect(),
        ..map_builder::LayerOptions::default()
    };
    // Where scripts send the player.
    let player_destinations = if layer.world.is_some() {
        player_destinations(&mir)?
    } else {
        BTreeSet::new()
    };
    let build_time = crate::timings::span("build the layer");
    let built = {
        let mut map_inputs = Vec::new();
        for map in &plan.maps {
            let elevations = map
                .runs
                .iter()
                .map(|run| map_builder::ElevationInput {
                    sampler: &map.sampler,
                    ground: map_builder::GroundTiles {
                        tiles: run.ground.as_ref().map_or(&[][..], |g| &g.tiles[..]),
                        squares: &run.squares,
                    },
                    art: &run.art,
                    placements: &run.placements,
                    blocked_hexes: &run.sliced.as_ref().expect("sliced above").blocked_hexes,
                    interior: run.interior.clone().map(|mut b| {
                        if layer.world.is_some() {
                            b.clamp_levels = true;
                        }
                        b
                    }),
                    level: run.level.clone(),
                    // Target B: one wall blocker per painted wall hex.
                    backdrop: run
                        .sliced
                        .as_ref()
                        .and_then(|s| s.backdrop.as_ref())
                        .map(|b| map_builder::BackdropBuild {
                            wall_hexes: b.wall_hexes.clone(),
                            under_floor: run.under_floor.clone(),
                        }),
                })
                .collect();
            let mut options = map.build_options.clone();
            options.standalone = inputs.standalone;
            // A whole-world layer leaves nobody off for want of room, and
            // no usable object closes a way.
            if layer.world.is_some() {
                options.place_every_critter = true;
                options.open_pinch_objects = true;
                options.keep_used_pockets = true;
                options.open_object_approaches = true;
                options.bridge_link_islands = true;
                options.exits_keep_ways = true;
                options.arrival_markers = arrival_markers(map, &player_destinations);
            }
            if let Some(interaction) = options.interaction.as_mut() {
                interaction.talk = crate::backdrop_stage::talkers(&mir, &map.critters)?;
                interaction.barter = crate::backdrop_stage::traders(&mir, &interaction.talk)?;
            }
            if map.backdrop.as_ref().is_some_and(|b| b.clean_descriptions) {
                options.clean_descriptions = true;
                options.display_names = crate::backdrop_stage::display_names(
                    &mir,
                    &map.references,
                    map.runs
                        .iter()
                        .flat_map(|r| r.placements.iter().map(|p| p.reference.as_str())),
                );
            }
            map_inputs.push(map_builder::MapInput {
                map_name: &map.stem,
                map_number: None,
                window: map.window,
                projection: &map.projection,
                elevations,
                entrance_elevation: map.entrance_elevation,
                cells: &map.builder_cells,
                critters: &map.critters,
                options,
            });
        }
        // The areas of a whole-world layer, by the map each is entered on: a
        // map can be the entrance of several.
        let mut points: BTreeMap<usize, Vec<crate::world::ArrivalPoint>> = BTreeMap::new();
        for point in layer
            .world
            .iter()
            .flat_map(|p| crate::world::arrival_points(p))
        {
            if let Some(m) = plan.maps.iter().position(|m| m.stem == point.stem) {
                points.entry(m).or_default().push(point);
            }
        }
        let landing = |m: usize, ground: &Ground| {
            let points = points.get(&m).into_iter().flatten();
            points
                .filter_map(|p| world_landing(&plan.maps[m], ground, p))
                .collect()
        };
        let start = layer.world.as_deref().and_then(crate::world::start_map);
        let starts = |m: usize, ground: &Ground| {
            let map = &plan.maps[m];
            let first = start.as_ref() == Some(&map.stem);
            world_starts(map, ground, first, &player_destinations)
        };
        let beyond = |cut: &map_builder::cut_off::CutOff,
                      reached: &map_builder::cut_off::Reached| {
            beyond_window(&mir, &plan.maps, cut, reached)
        };
        let rules = map_builder::cut_off::WorldRules {
            landing: &landing,
            starts: &starts,
            beyond: &beyond,
        };
        map_builder::build_layer(&map_builder::LayerInput {
            landing: layer.world.is_some().then_some(rules),
            layer_id: map::LAYER_ID,
            layer_name: &layer_name,
            base_files: &base,
            critter_art: &critter_art,
            maps: map_inputs,
            stairs: plan.stairs.clone(),
            options: layer_options,
        })
        .map_err(stage)?
    };
    drop(build_time);
    let mut built = built;
    // A whole-world layer: how many usable references (those the slicer
    // was told to keep one object: a usable kind or a scripted reference,
    // `world_objects`) were written with a wall prototype (none should be:
    // a wall never runs `use`). A static a script only names (to enable or
    // disable it) may stay a wall.
    let world_pruned = if layer.world.is_some() {
        let mut lines = world_pruned;
        let walls: Vec<String> =
            plan.maps
                .iter()
                .zip(&built.maps)
                .flat_map(|(map, b)| {
                    b.objects
                        .iter()
                        .filter(|o| {
                            o.pid >> 24 == 3
                                && map.runs.iter().any(|r| {
                                    r.slicer_config.object_references.contains(&o.reference)
                                })
                        })
                        .map(move |o| format!("{} on {}", o.reference, map.stem))
                })
                .collect();
        lines.push(format!(
            "usable references written with a wall prototype: {}{}",
            walls.len(),
            if walls.is_empty() {
                String::new()
            } else {
                format!(" ({})", walls.join(", "))
            }
        ));
        lines
    } else {
        world_pruned
    };

    // Target B: every painted map's backdrop into the layer, before it is
    // written (`crate::backdrop_stage::compose`).
    let mut backdrops: Vec<Option<backdrop::Report>> = Vec::new();
    let mut interaction: Vec<Option<crate::backdrop_stage::InteractionReport>> = Vec::new();
    // Per painted map, the pixels each elevation's exit grids stamped.
    let mut exit_stamps: Vec<Vec<(u8, u64)>> = Vec::new();
    let hub_picture: Vec<bool> = plan
        .hubs
        .iter()
        .map(|h| h.options.below_deck == hub::BelowDeck::Picture)
        .collect();
    {
        let _t = crate::timings::span("compose the backdrops");
        for (m, map) in plan.maps.iter_mut().enumerate() {
            // A logic-only build composes no picture.
            let Some(settings) = map.backdrop.clone().filter(|_| !logic_only) else {
                backdrops.push(None);
                interaction.push(None);
                exit_stamps.push(Vec::new());
                continue;
            };
            // A district draws its region and the margin past it.
            let keep = match &map.district {
                Some(d) => {
                    let frame = map_builder::walk::Frame::new(&map.window, &map.projection)
                        .map_err(stage)?;
                    Some(map_builder::districts::district_masks(&frame, &d.split, d.index).context)
                }
                None => None,
            };
            let mut painted = Vec::new();
            for run in &map.runs {
                let mut ground = run
                    .ground_image
                    .as_ref()
                    .and_then(crate::backdrop_stage::ground_planes);
                let mut statics = run
                    .sliced
                    .as_ref()
                    .and_then(|s| s.backdrop.as_ref())
                    .and_then(crate::backdrop_stage::statics_planes);
                let mut under_floor = run
                    .sliced
                    .as_ref()
                    .and_then(|s| s.backdrop.as_ref())
                    .and_then(|b| {
                        crate::backdrop_stage::under_floor_planes(run.ground_image.as_ref(), b)
                    });
                if let Some(keep) = &keep {
                    for planes in ground
                        .iter_mut()
                        .chain(statics.iter_mut())
                        .chain(under_floor.iter_mut())
                    {
                        crate::backdrop_stage::keep_context(planes, keep);
                    }
                }
                painted.push(crate::backdrop_stage::Painted {
                    elevation: run.elevation,
                    ground,
                    statics,
                    under_floor,
                });
            }
            // A plaza vignette: the picture fades to dark away from the
            // plaza (before the exit stamps, which stay bright).
            if let Some(hexes) = &map.plaza {
                for p in &mut painted {
                    for g in p
                        .ground
                        .iter_mut()
                        .chain(p.under_floor.iter_mut())
                        .chain(p.statics.iter_mut())
                    {
                        hub::plaza_fade(g, hexes, &palette_map);
                    }
                }
            }
            // A hub map: every exit grid stamped into the floor (contracts
            // 12.6, "Exits seen").
            let mut stamped: Vec<(u8, u64)> = Vec::new();
            if map.hub.is_some() {
                let marks = hub::exit_marks(&built.maps[m]);
                for p in &mut painted {
                    let Some(marks) = marks.get(&p.elevation) else {
                        continue;
                    };
                    let s = foundry_render::ExitStamp::new(marks)
                        .with_palette(|c| palette_map.colour(palette_map.nearest(c)));
                    let mut n = 0;
                    for g in p.ground.iter_mut().chain(p.under_floor.iter_mut()) {
                        n += hub::stamp(g, &s, &palette_map, false);
                    }
                    if let Some(statics) = p.statics.as_mut() {
                        n += hub::stamp(statics, &s, &palette_map, true);
                    }
                    stamped.push((p.elevation, n));
                }
            }
            // A hub pocket's context: the level below, composed alone.
            let picture = map
                .hub
                .as_ref()
                .and_then(|h| hub_picture.get(h.hub_index).copied())
                .unwrap_or(false)
                && map.context_run.is_some();
            let context = match map.context_run.as_deref() {
                Some(run) => crate::backdrop_stage::compose_alone(
                    &crate::backdrop_stage::Painted {
                        elevation: 0,
                        ground: run
                            .ground_image
                            .as_ref()
                            .and_then(crate::backdrop_stage::ground_planes),
                        statics: run
                            .sliced
                            .as_ref()
                            .and_then(|s| s.backdrop.as_ref())
                            .and_then(crate::backdrop_stage::statics_planes),
                        under_floor: None,
                    },
                    &settings,
                )?,
                None => None,
            };
            let mut context = context;
            let mut settings = settings;
            if picture && let Some(below) = context.as_mut() {
                let own: Vec<&backdrop::Planes> = painted
                    .iter()
                    .flat_map(|p| p.ground.iter().chain(p.statics.iter()))
                    .collect();
                hub::below_deck_picture(below, &own, &palette_map);
                settings.lower_level_dim = hub::BELOW_DECK_DIM;
            }
            if let Some(c) = map.context_run.as_deref_mut() {
                c.painted = context.clone();
            }
            exit_stamps.push(stamped);
            let stem = built.maps[m]
                .file
                .trim_start_matches("maps/")
                .trim_end_matches(".map")
                .to_owned();
            // The pick clearance over the objects as written (contracts
            // 12.4, "Interaction"), then the check over the finished planes.
            let drawn =
                map_builder::drawn::drawn_objects(&built.layer, &base, &format!("{stem}.map"))
                    .map_err(stage)?;
            let ids: BTreeSet<(u8, u32)> = built.maps[m]
                .objects
                .iter()
                .map(|o| (o.elevation, o.id))
                .collect();
            let mut clearance = Vec::new();
            for p in &mut painted {
                if let Some(statics) = p.statics.as_mut() {
                    let objects: Vec<&map_builder::drawn::DrawnObject> = drawn
                        .iter()
                        .filter(|o| {
                            o.elevation == p.elevation && ids.contains(&(o.elevation, o.id))
                        })
                        .collect();
                    clearance.push((
                        p.elevation,
                        crate::backdrop_stage::clear_picks(statics, &objects),
                    ));
                }
            }
            let (report, finished) = crate::backdrop_stage::compose(
                &mut built.layer,
                &stem,
                &palette_bytes,
                painted,
                context.as_ref(),
                &settings,
            )?;
            let checked =
                crate::backdrop_stage::check_picks(&drawn, &built.maps[m].objects, &finished);
            let dropped: Vec<String> = map
                .runs
                .iter()
                .flat_map(|run| {
                    run.placements
                        .iter()
                        .map(move |p| (run.elevation, p.reference.clone()))
                })
                .filter(|(_, r)| !built.maps[m].objects.iter().any(|o| &o.reference == r))
                .map(|(e, r)| format!("{r} (elevation {e})"))
                .collect();
            interaction.push(Some(crate::backdrop_stage::InteractionReport {
                clearance,
                checked,
                dropped,
            }));
            for (e, planes) in finished {
                if let Some(run) = map.runs.iter_mut().find(|r| r.elevation == e) {
                    run.painted = planes;
                }
            }
            backdrops.push(Some(report));
        }
    }

    // A town-map hub (`hub = true`, contracts 12.6): the account, the
    // lookup names, the town picture and the city table.
    let hub_done = if layer.hub {
        let _t = crate::timings::span("hub");
        Some(hub::finish(inputs, &mir, &plan, &mut built, &palette_map)?)
    } else {
        None
    };

    // A whole-world layer (`world = ...`, `crate::world`): the areas, the
    // lookup names, per-hub rendered town pictures (when `!logic_only`), the
    // shared town picture and the city table.
    let (world_done, world_town_pngs) = match &layer.world {
        Some(plan_text) => {
            let _t = crate::timings::span("world areas");
            let hub::WorldHubsDone {
                hubs: world_hubs,
                previews,
            } = if !plan.hubs.is_empty() && !logic_only {
                hub::finish_world_hubs(inputs, &mir, &plan, &mut built, &palette_map)?
            } else {
                hub::WorldHubsDone::default()
            };
            // Where each area is entered on its built map, by its marker.
            let mut places: BTreeMap<(String, String), (i32, i32)> = BTreeMap::new();
            for point in crate::world::arrival_points(plan_text) {
                let Some(m) = plan.maps.iter().position(|m| m.stem == point.stem) else {
                    continue;
                };
                if let Some(place) = built
                    .maps
                    .get(m)
                    .and_then(|b| arrival_place(&plan.maps[m], &ground_of(b), &point))
                {
                    places.insert((point.stem, point.marker), place);
                }
            }
            let marker_hex = |stem: &str, marker: &str| {
                places.get(&(stem.to_owned(), marker.to_owned())).copied()
            };
            let further: Vec<(String, String)> = plan
                .maps
                .iter()
                .filter_map(|m| {
                    let share = m.share.as_ref().filter(|s| s.number > 0)?;
                    Some((share.first.clone(), m.stem.clone()))
                })
                .collect();
            let done = crate::world::finish(
                inputs,
                plan_text,
                &mut built,
                &marker_hex,
                &world_hubs,
                &further,
            )?;
            (Some(done), previews)
        }
        None => (None, Vec::new()),
    };

    let write_time = crate::timings::span("write and verify the layer");
    if let Some(parent) = mod_dir.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    {
        let _t = crate::timings::span("write");
        built.layer.write(&mod_dir).map_err(stage)?;
    }
    let written = {
        // What is on disk is what a player loads: check that it is the
        // layer in memory, byte for byte, then verify that.
        let _t = crate::timings::span("check the written files");
        map::check_written(&mod_dir, &built.layer)?;
        &built.layer
    };
    let verified = {
        let _t = crate::timings::span("verify the layer");
        map_builder::verify_layer(written, &base).map_err(stage)?
    };
    let links = {
        let _t = crate::timings::span("verify the links");
        map_builder::verify_links(written, &base).map_err(stage)?
    };
    drop(write_time);
    let _report_time = crate::timings::span("previews, report, features");

    // Previews, features, the items page.
    let preview_time = crate::timings::span("previews");
    let gallery_dir = inputs.gallery_dir();
    if !logic_only {
        std::fs::create_dir_all(&gallery_dir).map_err(io(&gallery_dir))?;
    }
    // A logic-only build has no picture to preview.
    for map in plan.maps.iter().filter(|_| !logic_only) {
        for run in &map.runs {
            let sliced = run.sliced.as_ref().expect("sliced above");
            let (indexed, width, height) = match &run.ground {
                Some(ground) => map::compose_preview(ground, sliced),
                None => crate::backdrop_stage::preview(
                    run.painted.as_ref(),
                    &sliced.art,
                    &sliced.placements,
                ),
            };
            let name = if run.elevation == 0 {
                format!("map-{}.png", map.stem)
            } else {
                format!("map-{}-e{}.png", map.stem, run.elevation)
            };
            let path = gallery_dir.join(name);
            let png =
                crate::cache::cached_png(&store, &indexed, width, height, &palette_bytes, || {
                    let rgba = quantize::to_rgba(&indexed, &palette);
                    foundry_gallery::encode_png(&rgba, width, height).map_err(stage)
                })?;
            std::fs::write(&path, png).map_err(io(&path))?;
        }
    }
    if let Some((town, _)) = hub_done.as_ref().and_then(|d| d.picture.as_ref())
        && let Some(state) = plan.hubs.first()
        && !logic_only
    {
        let (one, three) = hub::picture_pngs(town, &palette)?;
        for (name, png) in [
            (format!("townmap-{}.png", state.stem), one),
            (format!("townmap-{}-3x.png", state.stem), three),
        ] {
            let path = gallery_dir.join(name);
            std::fs::write(&path, png).map_err(io(&path))?;
        }
    }
    for (town, stem) in &world_town_pngs {
        if logic_only {
            break;
        }
        let (one, three) = hub::picture_pngs(town, &palette)?;
        for (name, png) in [
            (format!("townmap-{stem}.png"), one),
            (format!("townmap-{stem}-3x.png"), three),
        ] {
            let path = gallery_dir.join(name);
            std::fs::write(&path, png).map_err(io(&path))?;
        }
    }
    // A hub pocket's world below, as composed (`map-<stem>-below.png`).
    for map in plan.maps.iter().filter(|_| !logic_only) {
        let Some(run) = map.context_run.as_deref() else {
            continue;
        };
        let Some(sliced) = run.sliced.as_ref() else {
            continue;
        };
        let (indexed, width, height) =
            crate::backdrop_stage::preview(run.painted.as_ref(), &sliced.art, &[]);
        let path = gallery_dir.join(format!("map-{}-below.png", map.stem));
        let png =
            crate::cache::cached_png(&store, &indexed, width, height, &palette_bytes, || {
                let rgba = quantize::to_rgba(&indexed, &palette);
                foundry_gallery::encode_png(&rgba, width, height).map_err(stage)
            })?;
        std::fs::write(&path, png).map_err(io(&path))?;
    }
    drop(preview_time);
    if let Some(catalogue) = catalogue.as_ref().filter(|_| !logic_only) {
        let _t = crate::timings::span("items page");
        crate::gallery::items_page(inputs, &catalogue.report.items, &palette)?;
    }
    let features_dir = inputs.out.join(map::FEATURES_DIR);
    std::fs::create_dir_all(&features_dir).map_err(io(&features_dir))?;
    for (m, map) in plan.maps.iter().enumerate() {
        let built_map = &built.maps[m];
        let entrance = usize::from(built_map.entrance_elevation);
        let run = map
            .runs
            .iter()
            .find(|r| usize::from(r.elevation) == entrance)
            .unwrap_or(&map.runs[0]);
        let mut people: Vec<Person> = built_map
            .report
            .critters
            .iter()
            .zip(&built_map.critter_elevations)
            .filter(|(_, e)| usize::from(**e) == entrance)
            .map(|(c, _)| Person {
                name: map.critters[c.index].name.clone(),
                reference: c.reference.clone(),
                hex: c.hex,
            })
            .collect();
        map::rank_people(&mut people);
        let features = MapFeatures {
            map_file: built_map.file.clone(),
            entry_hex: built_map.report.entry_hex,
            features: map::features(run.sliced.as_ref().expect("sliced above")),
            interior: map.interior.as_ref().map(|s| s.cell.clone()),
            people: if map.interior.is_some() {
                people
            } else {
                Vec::new()
            },
            game: Some(inputs.game.id().to_owned()),
        };
        let json = serde_json::to_string_pretty(&features).map_err(stage)?;
        let stem = built_map
            .file
            .trim_start_matches("maps/")
            .trim_end_matches(".map");
        let path = features_dir.join(format!("{stem}.json"));
        std::fs::write(&path, json.clone() + "\n").map_err(io(&path))?;
        if m == 0 {
            std::fs::write(&features_path, json + "\n").map_err(io(&features_path))?;
        }
    }

    // The placement index beside the report, never inside the layer.
    let mut marker_nudge_notes: Vec<Vec<String>> = vec![Vec::new(); plan.maps.len()];
    let mut marker_cut_counts: Vec<map_builder::PlaceCutCounts> =
        vec![map_builder::PlaceCutCounts::default(); plan.maps.len()];
    {
        let _t = crate::timings::span("placement index");
        let (mut referenced, why) = crate::placements::referenced_of(&mir);
        if let Some(why) = why {
            crate::timings::note(format!("no referenced set: {why}"));
        }
        // A whole-world layer lists every usable reference it placed (or
        // left out) whatever its kind (`world_objects`: scripted or
        // script-named references, activators, furniture, containers,
        // terminals, script holders), so that a scripted activator's
        // program is attached and nothing usable goes missing from the
        // index without a trace.
        if layer.world.is_some() {
            for map in &plan.maps {
                referenced.extend(
                    map.build_options
                        .interactive
                        .iter()
                        .filter_map(|r| r.parse::<mir::FormKey>().ok()),
                );
            }
        }
        let referenced_keys: BTreeSet<String> =
            referenced.iter().map(ToString::to_string).collect();
        let mut linked_targets: BTreeSet<String> = BTreeSet::new();
        let mut grouped_refs: BTreeSet<String> = BTreeSet::new();
        for map in &plan.maps {
            for r in &map.references {
                let key = r.form.to_string();
                if let Some(target) = &r.linked_ref {
                    linked_targets.insert(target.to_string());
                }
                let parent = match map.groups.originals.get(&key) {
                    Some(orig) => orig.enable_parent.as_ref(),
                    None => r.enable_parent.as_ref(),
                };
                if let Some(parent) = parent {
                    grouped_refs.insert(key);
                    grouped_refs.insert(parent.reference.to_string());
                }
            }
        }
        let records = mir.records().ok();
        let (person_stay_places, unconditional_stay_targets) =
            collect_person_stay_places(&plan.maps, records.as_ref(), &player_destinations);
        let player_dest_refs: BTreeSet<String> = plan
            .maps
            .iter()
            .flat_map(|m| m.references.iter())
            .filter(|r| {
                !r.flags.deleted
                    && r.editor_id
                        .as_deref()
                        .is_some_and(|id| player_destinations.contains(&id.to_ascii_lowercase()))
            })
            .map(|r| r.form.to_string())
            .collect();
        let known: BTreeSet<String> = plan
            .maps
            .iter()
            .flat_map(|m| m.references.iter().map(|r| r.form.to_string()))
            .collect();
        let items = crate::placements::item_pids_of(built.loot.as_ref());
        // A district lists the references its region owns: every other
        // district's are its own to list (placed, unplaced, markers,
        // triggers), so each is named on one map.
        let owned: Vec<Option<Vec<mir::Reference>>> = plan
            .maps
            .iter()
            .map(|map| {
                if let Some(h) = map.hub.as_ref().filter(|h| h.level.is_some()) {
                    // A hub pocket lists what its level owns.
                    return Some(
                        map.references
                            .iter()
                            .filter(|r| h.owns(&r.form.to_string()))
                            .cloned()
                            .collect(),
                    );
                }
                let elsewhere = map.share.as_ref().map(|s| &s.elsewhere);
                (map.district.is_some() || elsewhere.is_some()).then(|| {
                    map.references
                        .iter()
                        .filter(|r| {
                            let [x, y, _] = r.transform.position;
                            map.district.as_ref().is_none_or(|d| {
                                d.split.owner_of([f64::from(x), f64::from(y)]) == Some(d.index)
                            }) && elsewhere.is_none_or(|e| !e.contains(&r.form.to_string()))
                        })
                        .cloned()
                        .collect()
                })
            })
            .collect();
        // The town-map exits, for the sim's vanish at the exit.
        let mut hub_exits: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for h in &plan.hubs {
            for (stem, exits) in h.plan.sim_exits(&built.maps) {
                hub_exits.entry(stem).or_default().extend(exits);
            }
        }
        // Whole-world layers: referenced invisible cell markers (e.g. MoveTo
        // targets) that sit in a map's loaded cells just past its 14,000-unit
        // MapWindow edge were clipped out of `map.references` and therefore
        // absent from `known`. Assign each deterministically to its closest
        // eligible map so scripts can land on the nearest walkable hex without
        // moving any map window.
        let out_of_window_markers: Vec<Vec<&mir::Reference>> = if layer.world.is_some() {
            assign_out_of_window_markers(&plan.maps, &known, &referenced_keys, &grouped_refs)
        } else {
            vec![Vec::new(); plan.maps.len()]
        };
        // The further maps' files: the stairs to and from one are ways for
        // the people, like a door.
        let further_files: BTreeSet<String> = plan
            .maps
            .iter()
            .zip(&built.maps)
            .filter(|(map, _)| map.share.as_ref().is_some_and(|s| s.number > 0))
            .map(|(_, b)| b.file.clone())
            .collect();
        let reaching_boxes = if layer.world.is_some() {
            boxes_from_outside(&plan.maps)
        } else {
            vec![Vec::new(); plan.maps.len()]
        };
        let landings = if layer.world.is_some() {
            landings(&plan.maps, &built.maps)
        } else {
            vec![Vec::new(); plan.maps.len()]
        };
        let stage_maps: Vec<crate::placements::StageMap<'_>> = plan
            .maps
            .iter()
            .zip(&built.maps)
            .zip(&owned)
            .enumerate()
            .map(|(m, ((map, built_map), owned))| {
                let references: &[mir::Reference] = owned.as_deref().unwrap_or(&map.references);
                let mut stage = crate::placements::StageMap::of_layer(
                    &map.stem,
                    references,
                    built_map,
                    map.people_skipped
                        .iter()
                        .map(|p| (p.reference.clone(), p.reason.clone()))
                        .chain(map.runs.iter().flat_map(|run| {
                            run.sliced.iter().flat_map(crate::placements::slicer_skips)
                        }))
                        .chain(map.groups.left.iter().cloned())
                        .collect(),
                );
                stage.copies = map
                    .critters
                    .iter()
                    .filter_map(|c| {
                        c.presence_of
                            .as_ref()
                            .map(|original| (c.reference.clone(), original.clone()))
                    })
                    .collect();
                stage.hostile =
                    crate::placements::hostile_of(catalogue.as_ref().map(|c| &c.report));
                stage.key_pids = crate::placements::key_pids_of(built.loot.as_ref());
                stage.originals = map.groups.originals.clone();
                stage.exits = exits_of(built_map);
                stage.world_grids = built_map.world_grids.clone();
                stage.exits.extend(stairs_off(built_map, &further_files));
                if let Some(exits) = hub_exits.get(&map.stem) {
                    stage
                        .exits
                        .extend(exits.iter().map(|(door, elevation, hex, to)| {
                            crate::placements::ExitFact {
                                door: door.clone(),
                                elevation: *elevation,
                                hex: *hex,
                                to: to.clone(),
                                grids: Vec::new(),
                            }
                        }));
                }
                if let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) {
                    // A whole-world layer's exterior: its hexes by source
                    // cell (`GetInCell` on a map of many cells).
                    if layer.world.is_some() && map.interior.is_none() {
                        stage.cells = crate::placements::cell_runs(&frame, &map.cells);
                    }
                    let placed: BTreeSet<&str> = built_map
                        .objects
                        .iter()
                        .map(|o| o.reference.as_str())
                        .collect();
                    stage.triggers = map_triggers(map, &ground_of(built_map), references, &frame);
                    stage.mines = crate::placements::mines(
                        references,
                        &frame,
                        catalogue.as_ref().map(|c| &c.catalogue),
                    );
                    if map.interior.is_some()
                        && let Some(records) = &records
                    {
                        stage.stair_doors =
                            hatches::over_stairs(built_map, references, &frame, &|base| {
                                records.base_object(base).ok().flatten()?.bounds
                            });
                    }
                    let surfaces = every_surface(map).filter(|_| !reaching_boxes[m].is_empty());
                    let from_outside = reaching_boxes[m].iter().map(|one| {
                        let mut spot = one.spot.clone();
                        (spot.elevation, spot.storeys) = trigger_elevation(
                            map,
                            &built_map.walkable,
                            surfaces.as_ref(),
                            &frame,
                            &one.reference,
                        );
                        spot
                    });
                    stage
                        .triggers
                        .extend(from_outside.filter(|t| !placed.contains(t.reference.as_str())));
                    if layer.world.is_some() {
                        let sources: BTreeMap<String, &mir::Reference> = references
                            .iter()
                            .chain(reaching_boxes[m].iter().map(|one| &one.reference))
                            .filter(|r| r.trigger_volume)
                            .map(|r| (r.form.to_string(), r))
                            .collect();
                        for spot in &mut stage.triggers {
                            let e = usize::from(spot.elevation);
                            let (Some(source), Some(mask)) =
                                (sources.get(&spot.reference), built_map.walkable.get(e))
                            else {
                                continue;
                            };
                            let through: BTreeSet<i32> = landings[m]
                                .iter()
                                .filter(|landing| arrivals::passed(mask, landing, spot, source))
                                .map(|landing| landing.hex)
                                .collect();
                            spot.passed = through.into_iter().collect();
                        }
                    }
                    stage.from_outside = reaching_boxes[m].iter().map(|b| &b.reference).collect();
                    // Nobody gets away from the map's rim: what is walked to
                    // stands further in.
                    let ground: Vec<Vec<bool>> = built_map
                        .walkable
                        .iter()
                        .map(|mask| map_builder::walk::without_rim(mask))
                        .collect();
                    // What stands outside the window goes to ground people
                    // come to.
                    let reached: Vec<Vec<bool>> = built_map
                        .walkable
                        .iter()
                        .zip(&built_map.elevations)
                        .map(|(mask, e)| {
                            let from: Vec<i32> = match &e.entrance {
                                Some(entrance) => vec![entrance.hex],
                                None => e.arrivals.iter().map(|(_, hex, _)| *hex).collect(),
                            };
                            map_builder::walk::reached_ground(mask, &from)
                        })
                        .collect();
                    stage.positions =
                        crate::placements::marker_spots(references, &placed, &frame, |r| {
                            marker_elevation(map, r)
                        });
                    let dead_refs: BTreeSet<&str> = map
                        .critters
                        .iter()
                        .filter(|c| c.dead)
                        .map(|c| c.reference.as_str())
                        .collect();
                    let copy_of: BTreeMap<&str, &str> = map
                        .critters
                        .iter()
                        .filter_map(|c| Some((c.reference.as_str(), c.presence_of.as_deref()?)))
                        .collect();
                    let by_ref_map: BTreeMap<String, &mir::Reference> =
                        references.iter().map(|r| (r.form.to_string(), r)).collect();
                    let mut arrival_hexes: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); ground.len()];
                    for (e, elev) in built_map.elevations.iter().enumerate() {
                        if let Some(en) = &elev.entrance {
                            arrival_hexes[e].insert(en.hex);
                        }
                        for (_, hex, _) in &elev.arrivals {
                            arrival_hexes[e].insert(*hex);
                        }
                    }
                    for exit in &built_map.report.exits {
                        let e = usize::from(built_map.entrance_elevation);
                        if let Some(set) = arrival_hexes.get_mut(e) {
                            set.insert(exit.return_hex);
                        }
                    }
                    for spot in &stage.positions {
                        if player_dest_refs.contains(&spot.reference)
                            && let Some(walk) = ground.get(usize::from(spot.elevation))
                            && let Some(set) = arrival_hexes.get_mut(usize::from(spot.elevation))
                        {
                            set.insert(map_builder::walk::inward(spot.hex, walk));
                        }
                    }
                    let mut base_needed: Vec<BTreeSet<i32>> = arrival_hexes.clone();
                    for exit in &stage.exits {
                        let e = usize::from(exit.elevation);
                        if let Some(set) = base_needed.get_mut(e) {
                            set.insert(exit.hex);
                            set.extend(exit.grids.iter().copied());
                        }
                    }
                    for obj in &built_map.objects {
                        if obj.hidden {
                            continue;
                        }
                        let cat = obj.pid >> 24;
                        let is_needed = cat == 0
                            || (cat == 2
                                && (map.build_options.interactive.contains(&obj.reference)
                                    || matches!(
                                        by_ref_map
                                            .get(&obj.reference)
                                            .and_then(|r| r.base_kind.as_deref()),
                                        Some("DOOR" | "CONT" | "TERM" | "ACTI")
                                    )));
                        if is_needed
                            && let Some(set) = base_needed.get_mut(usize::from(obj.elevation))
                        {
                            set.insert(obj.hex);
                        }
                    }
                    let mut placed_people: Vec<PeoplePlaces> = vec![BTreeMap::new(); ground.len()];
                    for obj in &built_map.objects {
                        if (obj.pid >> 24) == 1
                            && !dead_refs.contains(obj.reference.as_str())
                            && let Some(by_person) =
                                placed_people.get_mut(usize::from(obj.elevation))
                        {
                            let person = copy_of
                                .get(obj.reference.as_str())
                                .copied()
                                .unwrap_or(obj.reference.as_str())
                                .to_owned();
                            let has_uncond_on_elev = unconditional_stay_targets
                                .get(&person)
                                .is_some_and(|targets| {
                                    stage.positions.iter().any(|p| {
                                        p.elevation == obj.elevation
                                            && targets.iter().any(|t| t == &p.reference)
                                    })
                                });
                            if !has_uncond_on_elev {
                                by_person.entry(person).or_default().push((obj.hex, None));
                            }
                        }
                    }
                    let (nudge_notes, cut_counts) = place_markers_avoiding_cuts(
                        map.readability.units_per_hex,
                        &mut stage.positions,
                        references,
                        &ground,
                        &built_map.objects,
                        &stage.exits,
                        &frame,
                        &referenced_keys,
                        &linked_targets,
                        &grouped_refs,
                        &player_dest_refs,
                        &arrival_hexes,
                        &base_needed,
                        &person_stay_places,
                        &mut placed_people,
                        true,
                    );
                    marker_nudge_notes[m] = nudge_notes;
                    marker_cut_counts[m].add(cut_counts);
                    let surfaces = exterior_surfaces(
                        map,
                        &joined_elevations(built_map.entrance_elevation, &built_map.links),
                    );
                    // A split source's outside markers go on its first
                    // district only.
                    if map.interior.is_none()
                        && map.district.as_ref().is_none_or(|d| d.index == 0)
                        && map
                            .hub
                            .as_ref()
                            .is_none_or(|h| h.level.is_none_or(|l| l == h.lowest))
                        && let Some(records) = &records
                        && let Some(worldspace) = worldspace_form(&map.cells)
                    {
                        stage.outside = crate::placements::outside_markers(
                            records,
                            &worldspace,
                            &frame,
                            &known,
                            &map.yaw,
                            |p| outside_elevation(map, surfaces.as_ref(), p),
                        );
                    }
                    if !out_of_window_markers[m].is_empty() {
                        let existing: BTreeSet<String> = stage
                            .outside
                            .iter()
                            .map(|o| o.spot.reference.clone())
                            .collect();
                        for r in &out_of_window_markers[m] {
                            let key = r.form.to_string();
                            if existing.contains(&key) {
                                continue;
                            }
                            let [x, y, _] = r.transform.position;
                            let want_elev = if map.interior.is_some() {
                                marker_elevation(map, r)
                            } else {
                                outside_elevation(map, surfaces.as_ref(), r.transform.position)
                            };
                            if let Some((elev, hex)) = snap_out_of_window_marker_hex(
                                &frame,
                                &reached,
                                want_elev,
                                f64::from(x),
                                f64::from(y),
                            ) {
                                stage.outside.push(crate::placements::OutsideSpot {
                                    spot: crate::placements::MarkerSpot {
                                        reference: key,
                                        elevation: elev,
                                        hex,
                                    },
                                    base: Some(r.base.to_string()),
                                    base_kind: r.base_kind.clone(),
                                });
                            }
                        }
                        stage
                            .outside
                            .sort_by(|a, b| a.spot.reference.cmp(&b.spot.reference));
                    }
                    crate::placements::off_the_rim(
                        stage.positions.iter_mut(),
                        true,
                        &built_map.walkable,
                        &reached,
                    );
                    crate::placements::off_the_rim(
                        stage.outside.iter_mut().map(|o| &mut o.spot),
                        false,
                        &built_map.walkable,
                        &reached,
                    );
                    let (out_notes, out_cuts) = avoid_cuts_on_outside_markers(
                        map.readability.units_per_hex,
                        &mut stage.outside,
                        &ground,
                        &built_map.objects,
                        &stage.exits,
                        &frame,
                        &player_dest_refs,
                        &arrival_hexes,
                        &base_needed,
                        &person_stay_places,
                        &mut placed_people,
                        true,
                    );
                    marker_nudge_notes[m].extend(out_notes);
                    marker_cut_counts[m].add(out_cuts);
                }
                stage.interior = map.interior.is_some();
                if layer.world.is_some() {
                    let source = match &map.interior {
                        Some(scene) => Some(scene.form.clone()),
                        None => worldspace_form(&map.cells).map(|w| w.to_string()),
                    };
                    let shows = crate::placements::Shows {
                        window: map.window,
                        yaw: map.yaw,
                    };
                    stage.shows = source.map(|source| (source, shows));
                }
                stage.walkable = built_map
                    .walkable
                    .iter()
                    .enumerate()
                    .map(|(e, mask)| (e as u8, mask.clone()))
                    .collect();
                if let Some(h) = &map.hub {
                    match h.level {
                        Some(level) => {
                            stage.pocket = Some(crate::placements::PocketTag {
                                hub: h.name.clone(),
                                level,
                                of: h.of,
                            });
                        }
                        None => stage.hub = Some(h.name.clone()),
                    }
                }
                stage.items = items.clone();
                if m == 0 {
                    let kinds = made.iter().zip(&built.moulds);
                    stage.made = kinds
                        .map(|(one, mould)| {
                            crate::placements::MadeKind::new(&one.reference.base, &one.at, mould)
                        })
                        .collect();
                    let kinds = chests.iter().zip(&built.chests);
                    stage.made.extend(kinds.filter_map(|(one, chest)| {
                        let (base, chest) = (&one.reference.base, chest.as_ref()?);
                        let nowhere = BTreeSet::new();
                        Some(crate::placements::MadeKind::new(base, &nowhere, chest))
                    }));
                }
                stage.world_yaw_deg = map.yaw.degrees();
                stage.district = map
                    .district
                    .as_ref()
                    .map(|d| crate::placements::DistrictTag {
                        split: d.split.name.clone(),
                        index: d.index,
                        of: d.of,
                    });
                stage
            })
            .collect();
        crate::placements::write_for_stage(
            &inputs.out,
            &mod_dir,
            inputs.game,
            &stage_maps,
            &referenced,
            records.as_ref(),
            &going_rounds(&plan, records.as_ref())?,
        )
        .map_err(stage)?;
    }

    let report = report_text(
        inputs,
        layer,
        &plan,
        &built,
        &budgets,
        &verified,
        &links,
        catalogue.as_ref().map(|c| &c.report),
        &critter_art,
        &presence_notes,
        &marker_nudge_notes,
        &marker_cut_counts,
        redirected,
        started.elapsed().as_secs_f64(),
    );
    let mut report = report;
    target_b_section(
        &mut report,
        &plan,
        &built,
        &backdrops,
        &interaction,
        &under.line(),
    );
    let problems: usize = interaction
        .iter()
        .zip(&built.maps)
        .filter_map(|(i, b)| Some(i.as_ref()?.problems(b.backdrop.as_ref())))
        .sum();
    if problems > 0 {
        eprintln!(
            "warning: Target B interaction check: {problems} problems (map-report.md, \"interaction check\")"
        );
    }
    let pieces = layer_pieces(&built);
    if !pieces.is_empty() {
        eprintln!(
            "warning: {} large pieces of ground are cut off from their map's main ground \
             (map-report.md, \"Ground in more than one piece\")",
            pieces.len()
        );
    }
    if let Some(done) = &hub_done {
        let text = hub::report_text(&plan, &built, done, &exit_stamps);
        report.push('\n');
        report.push_str(&text);
        let path = inputs.out.join("hub-report.md");
        std::fs::write(&path, text).map_err(io(&path))?;
    }
    if let Some(done) = &world_done {
        report.push_str("\n## World areas\n\n");
        for line in world_pruned.iter().chain(&done.lines) {
            report.push_str(&format!("- {line}\n"));
        }
    }
    if logic_only {
        // After the title and the game (the second line, which tools read).
        let mut lines: Vec<&str> = report.splitn(3, '\n').collect();
        let rest = if lines.len() == 3 { lines.pop() } else { None };
        let mut text = lines.join("\n");
        text.push_str(&format!(
            "\n\n**Logic-only build** (`--logic-only`, map stage key tag `{}`): every placed \
             object, link, exit and trigger on a blank floor with placeholder art; nothing \
             rendered, no ground, no backdrop picture. Not for playing or for pictures.\n",
            crate::logic_only::KEY_TAG
        ));
        if let Some(rest) = rest {
            text.push('\n');
            text.push_str(rest);
        }
        report = text;
    }
    let report_path = inputs.out.join("map-report.md");
    std::fs::write(&report_path, report).map_err(io(&report_path))?;
    crate::logic_only::mark(&inputs.out, logic_only, &layer.name)?;

    let start = &built.maps[0];
    let summary = MapSummary {
        reused: false,
        map_file: start.file.clone(),
        map_number: start.number,
        references: plan.maps.iter().map(|m| m.references.len()).sum(),
        art_entries: plan
            .maps
            .iter()
            .flat_map(|m| &m.runs)
            .map(|r| r.art.len())
            .sum(),
        placements: plan
            .maps
            .iter()
            .flat_map(|m| &m.runs)
            .map(|r| r.placements.len())
            .sum(),
        floor_tiles: plan
            .maps
            .iter()
            .flat_map(|m| &m.runs)
            .map(|r| r.ground.as_ref().map_or(0, |g| g.tiles.len()))
            .sum(),
        walkable_hexes: built
            .maps
            .iter()
            .flat_map(|m| &m.elevations)
            .map(|e| e.walk.walkable)
            .sum(),
        blockers: built
            .maps
            .iter()
            .flat_map(|m| &m.elevations)
            .map(|e| e.blockers)
            .sum(),
        exits: built
            .maps
            .iter()
            .map(|m| m.report.exits.len() + m.links.len())
            .sum(),
        maps: start.report.maps.len(),
        layer_files: verified.frm
            + verified.art_lists
            + verified.prototype_lists
            + verified.prototypes
            + verified.messages
            + verified.maps.len(),
        critters: built.maps.iter().map(|m| m.report.critters.len()).sum(),
    };
    crate::timings::note(format!("cache store: {}", store.summary()));
    assets.note();
    let maps_dir = cache_dir.join("maps");
    std::fs::create_dir_all(&maps_dir).map_err(io(&maps_dir))?;
    for (stem, key) in &per_map_keys {
        let path = maps_dir.join(format!("{stem}.key"));
        std::fs::write(&path, key).map_err(io(&path))?;
    }
    std::fs::write(&summary_path, summary.to_cache()).map_err(io(&summary_path))?;
    std::fs::write(&key_path, key).map_err(io(&key_path))?;
    Ok(summary)
}

// --- The report -----------------------------------------------------------

/// `## Target B`: per painted map its settings, what the slicer painted,
/// the backdrop written, the wall blockers, the share of walkable hexes
/// the camera can centre on and, for a district, its split and seams.
/// Nothing for a layer without a painted map or a district.
fn target_b_section(
    text: &mut String,
    plan: &Plan,
    built: &map_builder::BuiltLayer,
    backdrops: &[Option<backdrop::Report>],
    interaction: &[Option<crate::backdrop_stage::InteractionReport>],
    under_line: &str,
) {
    if plan
        .maps
        .iter()
        .all(|m| m.backdrop.is_none() && m.district.is_none())
    {
        return;
    }
    let _ = writeln!(text, "\n## Target B\n");
    if plan.maps.iter().any(|m| m.backdrop.is_some()) {
        let _ = writeln!(text, "- {under_line}");
        if let Some(cap) = built
            .maps
            .iter()
            .find_map(|m| m.backdrop.as_ref().and_then(|b| b.under_floor_cap.as_ref()))
        {
            let _ = writeln!(text, "- {}", cap.to_line());
        }
        let _ = writeln!(text);
    }
    for (m, map) in plan.maps.iter().enumerate() {
        if map.backdrop.is_none() && map.district.is_none() {
            continue;
        }
        let built_map = &built.maps[m];
        let _ = writeln!(text, "### Map `{}`\n", built_map.file);
        if let Some(settings) = &map.backdrop {
            for line in settings.lines() {
                let _ = writeln!(text, "- {line}");
            }
        }
        for run in &map.runs {
            let Some(b) = run.sliced.as_ref().and_then(|s| s.backdrop.as_ref()) else {
                continue;
            };
            let st = &b.stats;
            let _ = writeln!(
                text,
                "- elevation {}: painted {} references ({} interactive made sprites), {} by {} \
                 pixels at ({}, {}); floor {} px, upright {} px ({} faded, {} snapped to a wall \
                 hex, {} clamped, {} dropped); {} wall hexes; triangles {} floor, {} cut, {} \
                 ceiling; {} render windows",
                run.elevation,
                st.references,
                st.interactive_sprites,
                b.width,
                b.height,
                b.origin[0],
                b.origin[1],
                st.floor_pixels,
                st.upright_pixels,
                st.faded_pixels,
                st.snapped_pixels,
                st.clamped_pixels,
                st.dropped_pixels,
                b.wall_hexes.len(),
                st.floor_triangles,
                st.cut_triangles,
                st.ceiling_triangles,
                st.windows
            );
            if let Some(f) = &run.fade_floor {
                let _ = writeln!(
                    text,
                    "- elevation {}: {} (cap {})",
                    run.elevation,
                    f.to_line(),
                    run.tile_cap
                );
            }
            let config = run.slicer_config.backdrop.as_ref();
            let _ = writeln!(
                text,
                "- elevation {}: floor {}: {} references flattened, {} triangles split along the \
                 reference's lattice, {} pixels under the plane dropped; floorplate {}: {} floor \
                 pixels raised over walkable hexes, {} sunk pixels dropped, {} kerb or threshold pixels; {} shadow skirts left out \
                 ({} references)",
                run.elevation,
                if config.is_some_and(|c| c.floor_mode.reference().is_some()) {
                    "navmesh_flat"
                } else {
                    "as built"
                },
                st.flattened_references,
                st.warp_splits,
                st.below_plane_pixels,
                config.and_then(|c| c.floorplate.as_ref()).map_or_else(
                    || "off".to_owned(),
                    |f| format!(
                        "{} walkable and {} threshold hexes",
                        f.walkable_hexes.len(),
                        f.threshold_hexes.len()
                    )
                ),
                st.raised_floor_pixels,
                st.sunk_pixels,
                st.kerb_pixels,
                st.shadow_skirts,
                st.shadow_skirt_references
            );
            // The floorplate's walkable set against the builder's final one.
            if let (Some(f), Some(walkable)) = (
                config.and_then(|c| c.floorplate.as_ref()),
                built_map.walkable.get(usize::from(run.elevation)),
            ) {
                let plate: BTreeSet<i32> = f.walkable_hexes.iter().copied().collect();
                let blocked = plate
                    .iter()
                    .filter(|h| !walkable.get(**h as usize).copied().unwrap_or(false))
                    .count();
                let extra = walkable
                    .iter()
                    .enumerate()
                    .filter(|(h, w)| **w && !plate.contains(&(*h as i32)))
                    .count();
                let _ = writeln!(
                    text,
                    "- elevation {}: floorplate against the build: {blocked} plate hexes the build \
                     does not walk (painted walls, furniture, closed pockets), {extra} walkable \
                     hexes outside the plate (approaches opened)",
                    run.elevation
                );
            }
            if let Some(structure) = &st.structure {
                let _ = writeln!(text, "- elevation {}: structural filter:", run.elevation);
                for line in structure.to_markdown().lines() {
                    let _ = writeln!(text, "  {line}");
                }
            }
        }
        // A hub pocket: no flat fill inside the camera box (contracts 12.6,
        // "No background").
        if map.hub.as_ref().is_some_and(|h| h.level.is_some()) {
            let inside = hub::camera_box();
            for run in &map.runs {
                if let Some(planes) = &run.painted {
                    let _ = writeln!(
                        text,
                        "- elevation {}: flat fill inside the camera box: {} pixels (0 expected)",
                        run.elevation,
                        hub::flat_fill_pixels(planes, run.ground_image.as_ref(), &inside)
                    );
                    if !run.arrival_corridor.is_empty() {
                        let (covered, total) =
                            hub::arrival_occlusion(planes, &run.arrival_corridor);
                        let _ = writeln!(
                            text,
                            "- elevation {}: arrival corridor occlusion (measured on the finished \
                             planes): {covered} of {total} figure pixels painted by pieces in \
                             front ({:.1} %) over {} corridor hexes",
                            run.elevation,
                            if total == 0 {
                                0.0
                            } else {
                                100.0 * covered as f64 / total as f64
                            },
                            run.arrival_corridor.len()
                        );
                    }
                }
            }
        }
        for (e, walkable) in built_map.walkable.iter().enumerate() {
            let total = walkable.iter().filter(|w| **w).count();
            let inside = walkable
                .iter()
                .enumerate()
                .filter(|(h, w)| **w && map_builder::inside_view_border(*h as i32))
                .count();
            let _ = writeln!(
                text,
                "- elevation {e}: {inside} of {total} walkable hexes inside the camera box ({:.1} %)",
                if total == 0 {
                    100.0
                } else {
                    100.0 * inside as f64 / total as f64
                }
            );
        }
        if let Some(b) = &built_map.backdrop {
            let _ = writeln!(
                text,
                "- wall blockers per elevation {:?} (PID {:#010x}, `{}`; art FID {:#010x}, entry {}), \
                 {} wall hexes left to doors, {} library tiles not written",
                b.blockers,
                b.blocker_pid,
                b.blocker_file,
                b.art_fid,
                b.art_entry,
                b.skipped_on_doors,
                b.tiles_not_written
            );
            if b.under_floor_squares > 0 || b.under_floor_tiles > 0 {
                let _ = writeln!(
                    text,
                    "- under-floor tiles: {} squares drawn with {} tiles ({} new to the tile list)",
                    b.under_floor_squares, b.under_floor_tiles, b.under_floor_new
                );
            }
        }
        if let Some(Some(i)) = interaction.get(m) {
            for line in i.lines(built_map.backdrop.as_ref()) {
                let _ = writeln!(text, "{line}");
            }
        }
        if let Some(d) = &map.district {
            let _ = writeln!(
                text,
                "- district {} of {} of split `{}`",
                d.index, d.of, d.split.name
            );
            for line in &d.lines {
                let _ = writeln!(text, "  - {line}");
            }
        }
        if let Some(report) = &built_map.district {
            for line in report.lines() {
                let _ = writeln!(text, "- {line}");
            }
        }
        let _ = writeln!(text);
        if let Some(settings) = &map.routes {
            for line in settings.lines() {
                let _ = writeln!(text, "- {line}");
            }
            let _ = writeln!(text);
        }
        if let Some(plan) = &map.build_options.routes {
            let _ = writeln!(text, "{}", plan.to_markdown());
        }
        if let Some(report) = &built_map.routes {
            let _ = writeln!(text, "{}", report.to_markdown());
        }
        if let Some(Some(report)) = backdrops.get(m) {
            let _ = writeln!(text, "{}", report.to_markdown());
        }
    }
}

fn elevation_reach(text: &mut String, e: &map_builder::ElevationReport) {
    let components = &e.components;
    let total: usize = components.sizes.iter().sum();
    let main = components
        .main
        .and_then(|m| components.sizes.get(m))
        .copied()
        .unwrap_or(0);
    let largest: Vec<String> = components
        .sizes
        .iter()
        .take(6)
        .map(ToString::to_string)
        .collect();
    let _ = writeln!(
        text,
        "- walkable {} hexes; {} components ({} hexes); the main one holds {} ({:.1} %); largest {}",
        e.walk.walkable,
        components.sizes.len(),
        total,
        main,
        if total == 0 {
            0.0
        } else {
            100.0 * main as f64 / total as f64
        },
        if largest.is_empty() {
            "none".to_owned()
        } else {
            largest.join(", ")
        }
    );
    if let Some(entrance) = &e.entrance {
        let _ = writeln!(
            text,
            "- entrance hex {}: {:?}; in the largest component: {}",
            entrance.hex,
            entrance.sight,
            if entrance.in_main { "yes" } else { "no" }
        );
    }
    let _ = writeln!(
        text,
        "- passages {} ({} hexes opened); islands left {}; blockers {}; objects {}",
        e.passages.len(),
        e.opened_hexes,
        e.islands_left.len(),
        e.blockers,
        e.objects
    );
    for island in &e.islands_left {
        let _ = writeln!(
            text,
            "- island left: {} hexes at {} holding {}: {}",
            island.island_size,
            island.island_hex,
            island.holds.join(", "),
            island.reason
        );
    }
    if let Some((reached, planned)) = e.reached {
        let _ = writeln!(
            text,
            "- reached from the layer's start through links: {reached} of {planned} walkable hexes ({:.1} %)",
            if planned == 0 {
                0.0
            } else {
                100.0 * reached as f64 / planned as f64
            }
        );
    }
    for island in &e.islands {
        let way = if island.way.is_empty() {
            String::new()
        } else {
            let shown: Vec<String> = island
                .way
                .iter()
                .take(6)
                .map(|(hex, what)| format!("{hex} ({what})"))
                .collect();
            format!(
                "; in the way: {}{}",
                shown.join(", "),
                if island.way.len() > 6 { ", ..." } else { "" }
            )
        };
        let _ = writeln!(
            text,
            "- island {} hexes at {}: {}; {}{}{}",
            island.size,
            island.first_hex,
            if island.ground_joins {
                "the ground joins it to the main component"
            } else if island.joins_with_tolerance {
                "the ground keeps it apart under this coverage rule, the tolerance rule would join it"
            } else {
                "the ground keeps it apart"
            },
            match island.reached {
                Some(true) => "reached through links",
                Some(false) => "NOT reached through links",
                None => "reach unknown",
            },
            if island.holds.is_empty() {
                String::new()
            } else {
                format!("; holds {}", island.holds.join(", "))
            },
            way
        );
    }
    for (hex, size, holds) in &e.closed {
        let _ = writeln!(
            text,
            "- closed as unreached: {size} hexes at {hex}{}",
            if holds.is_empty() {
                String::new()
            } else {
                format!(", holding {}", holds.join(", "))
            }
        );
    }
    for perch in &e.perches {
        let _ = writeln!(
            text,
            "- occupied perch: {} hexes at hex {}, holds {} (not reached from the start)",
            perch.size,
            perch.hex,
            perch.holds.join(", ")
        );
    }
    match &e.lost_to_closing {
        Some(lost) if lost.is_empty() => {
            if !e.closed.is_empty() || !e.perches.is_empty() {
                let _ = writeln!(text, "- critters lost to closing: none");
            }
        }
        Some(lost) => {
            let _ = writeln!(text, "- critters LOST to closing: {}", lost.join(", "));
        }
        None => {}
    }
    for passage in &e.passages {
        if passage.island_size == 0 {
            let _ = writeln!(
                text,
                "- slope {} to {}: opened {:?}, the source walks it",
                passage.from, passage.to, passage.opened
            );
            continue;
        }
        if passage.is_raised() {
            let _ = writeln!(
                text,
                "- raised ground {} to {}: opened {:?}, the source walks it; joins {} hexes at {} holding {}",
                passage.from,
                passage.to,
                passage.opened,
                passage.island_size,
                passage.island_hex,
                passage.holds[1..].join(", ")
            );
            continue;
        }
        let _ = writeln!(
            text,
            "- passage {} to {}: {} hexes, joins an island of {} holding {}",
            passage.from,
            passage.to,
            passage.length,
            passage.island_size,
            passage.holds.join(", ")
        );
    }
    for (what, hex, component) in &e.arrivals {
        let _ = writeln!(
            text,
            "- {what} on hex {hex}: {}",
            match component {
                Some(c) if Some(*c) == components.main => "in the main component".to_owned(),
                Some(c) => format!("component {c}, NOT the main one"),
                None => "on no walkable component".to_owned(),
            }
        );
    }
    let r = &e.readability;
    let _ = writeln!(
        text,
        "- readability: {} walkable hexes, clear {}, behind {}, covered {}; open floor {:.1} %",
        r.walkable_hexes,
        r.clear,
        r.behind,
        r.covered,
        100.0 * r.open_floor_ratio
    );
    let _ = writeln!(text, "- people here: {}", e.critters.len());
}

/// How far from a marker or its arrival point the player may be put down,
/// in hexes.
const ARRIVAL_REACH: i32 = 12;

/// Where the player who travels to a marker over the world map is put down
/// on a built map (contracts 14.57), as (elevation, hex): beside the
/// reference the marker links to, which is where the source puts him, on
/// ground that is joined to the rest of the map ([`joined_ground`]), and in
/// the trigger volumes that reference lies in when the reach has such a hex;
/// for a satellite area without one, beside the marker. `None`: at the map's
/// own entrance.
fn arrival_place(
    map: &MapRun,
    built: &Ground,
    point: &crate::world::ArrivalPoint,
) -> Option<(i32, i32)> {
    let find = |form: &str| map.references.iter().find(|r| r.form.to_string() == form);
    let marker = find(&point.marker)?;
    let frame = map_builder::walk::Frame::new(&map.window, &map.projection).ok()?;
    let near = |r: &mir::Reference, ground: &dyn Fn(usize, i32) -> bool| {
        let e = marker_elevation(map, r);
        let [x, y, _] = r.transform.position;
        let centre = frame.hex_of_source(f64::from(x), f64::from(y))?;
        let walkable = built.walkable.get(usize::from(e))?;
        let hex = (0..=ARRIVAL_REACH).find_map(|radius| {
            map_builder::exits::hexes_around(centre, radius, true)
                .into_iter()
                .filter(|h| {
                    walkable.get(*h as usize).copied().unwrap_or(false)
                        && map_builder::inside_view_border(*h)
                        && ground(usize::from(e), *h)
                })
                .min()
        })?;
        Some((i32::from(e), hex))
    };
    // Not on a door's grid: he would leave again at once.
    let (grids, entry) = (&built.grids, built.entry);
    let mut grounds: BTreeMap<usize, BTreeSet<i32>> = BTreeMap::new();
    for (e, walkable) in built.walkable.iter().enumerate() {
        let entry = (entry.0 == e).then_some(entry.1);
        grounds.insert(e, joined_ground(walkable, entry));
    }
    marker
        .linked_ref
        .as_ref()
        .and_then(|link| find(&link.to_string()))
        .and_then(|arrival| {
            let good =
                |e: usize, hex: i32| grounds[&e].contains(&hex) && !grids.contains(&(e, hex));
            let (elevation, nearest) = near(arrival, &good)?;
            let volumes = volumes_beside(map, built, &frame, arrival, nearest);
            near(arrival, &|e, hex| good(e, hex) && volumes.keep(hex))
                .or(Some((elevation, nearest)))
        })
        .or_else(|| {
            point
                .at_marker
                .then(|| near(marker, &|_, _| true))
                .flatten()
        })
}

/// The ground of a built map, for [`arrival_place`].
fn ground_of(built: &map_builder::BuiltMap) -> Ground {
    Ground {
        walkable: built.walkable.clone(),
        grids: exits_of(built)
            .into_iter()
            .flat_map(|e| {
                let elevation = usize::from(e.elevation);
                e.grids.into_iter().map(move |hex| (elevation, hex))
            })
            .collect(),
        entry: (
            usize::from(built.entrance_elevation),
            built.report.entry_hex,
        ),
        placed: built.objects.iter().map(|o| o.reference.clone()).collect(),
    }
}

/// Where the world map lands on `map` ([`arrival_place`]), for the exit
/// beside it (contracts 14.129), with the hexes of its elevation in trigger
/// volumes.
fn world_landing(
    map: &MapRun,
    ground: &Ground,
    point: &crate::world::ArrivalPoint,
) -> Option<map_builder::arrival_exits::WorldLanding> {
    // Without a place of its own an area is entered at the map's entrance.
    let entry = (i32::try_from(ground.entry.0).ok()?, ground.entry.1);
    let (elevation, hex) = arrival_place(map, ground, point).unwrap_or(entry);
    let elevation = u8::try_from(elevation).ok()?;
    let frame = map_builder::walk::Frame::new(&map.window, &map.projection).ok()?;
    Some(map_builder::arrival_exits::WorldLanding {
        elevation,
        hex,
        triggers: trigger_hexes(map, ground, &frame, elevation),
    })
}

/// The hexes of an elevation in trigger volumes.
fn trigger_hexes(
    map: &MapRun,
    ground: &Ground,
    frame: &map_builder::walk::Frame,
    elevation: u8,
) -> BTreeSet<i32> {
    let mut volumes = map_triggers(map, ground, &map.references, frame);
    volumes.retain(|v| v.elevation == elevation);
    (0..map_builder::walk::HEXES as i32)
        .filter(|h| volumes.iter().any(|v| covers(v, *h)))
        .collect()
}

/// How far (steps) from a hex a script puts the player on he may come to
/// stand: ground that near counts as entered by the script.
const SCRIPT_REACH: i32 = 5;

/// Where on a whole-world map somebody stands who came by no exit (contracts
/// 14.138): at the entrance of an exterior and of the map the game begins on,
/// and where scripts put the player.
fn world_starts(
    map: &MapRun,
    ground: &Ground,
    first: bool,
    player_destinations: &BTreeSet<String>,
) -> Vec<(usize, i32)> {
    let mut out = Vec::new();
    if first || map.interior.is_none() {
        out.push(ground.entry);
    }
    for (elevation, hex) in script_places(map, player_destinations) {
        let elevation = usize::from(elevation);
        let Some(walkable) = ground.walkable.get(elevation) else {
            continue;
        };
        let near = map_builder::exits::hexes_around(hex, SCRIPT_REACH, true);
        out.extend(
            near.into_iter()
                .filter(|h| walkable.get(*h as usize) == Some(&true))
                .map(|h| (elevation, h)),
        );
    }
    out
}

/// Why nobody may be put down behind the door of cut-off ground: a lock, a
/// script or its absence would be passed by.
fn shut_door(
    mir: &mir::Mir,
    maps: &[MapRun],
    cut: &map_builder::cut_off::CutOff,
) -> Option<String> {
    let find = |form: &str| {
        let mut all = maps.iter().flat_map(|m| &m.references);
        all.find(|r| r.form.to_string() == form)
    };
    let Some(door) = find(&cut.door) else {
        return Some(format!("its door {} is not known", cut.door));
    };
    let partner = door.teleport.as_ref().map(|t| t.door.to_string());
    let partner = partner.and_then(|form| find(&form));
    let scripted = mir
        .records()
        .ok()
        .and_then(|records| records.base_object(&door.base).ok().flatten())
        .is_none_or(|base| base.script.is_some());
    passed_by(door, partner, scripted).map(|what| format!("its door {} {what}", cut.door))
}

/// What of a door somebody put down behind it would pass by.
fn passed_by(
    door: &mir::Reference,
    partner: Option<&mir::Reference>,
    scripted: bool,
) -> Option<&'static str> {
    if door.lock.is_some() || partner.is_some_and(|p| p.lock.is_some()) {
        Some("is locked")
    } else if door.flags.initially_disabled {
        Some("is hidden at the start")
    } else {
        scripted.then_some("has a script of its own")
    }
}

/// Whether the source leads from ground a map's window cuts off to ground of
/// the world that is reached (contracts 14.138, [`beyond`]).
fn beyond_window(
    mir: &mir::Mir,
    maps: &[MapRun],
    cut: &map_builder::cut_off::CutOff,
    reached: &map_builder::cut_off::Reached,
) -> map_builder::cut_off::Beyond {
    use map_builder::cut_off::Beyond;
    let frame_of = |map: &MapRun| map_builder::walk::Frame::new(&map.window, &map.projection).ok();
    let map = &maps[cut.map];
    let Some(frame) = frame_of(map) else {
        return Beyond::No("its map has no window".to_owned());
    };
    // The meshes lie in the source; a turned map turns its points.
    let back = map.yaw.inverse();
    let from: Vec<[f64; 2]> = cut
        .hexes
        .iter()
        .filter_map(|h| frame.hex_centre_tile(*h))
        .map(|c| frame.source_of_tile(c))
        .map(|[x, y]| back.apply_xy64(x, y))
        .collect();
    let hex_on = |map: &MapRun, frame: &map_builder::walk::Frame, [x, y]: [f64; 2]| {
        let [x, y] = map.yaw.apply_xy64(x, y);
        frame.hex_of_source(x, y)
    };
    let neighbours: Vec<(usize, &MapRun, map_builder::walk::Frame)> = maps
        .iter()
        .enumerate()
        .filter(|(_, m)| m.interior.is_none() && m.worldspace.eq_ignore_ascii_case(&map.worldspace))
        .filter_map(|(k, m)| Some((k, m, frame_of(m)?)))
        .collect();
    let country = beyond::Worldspace {
        mir,
        name: &map.worldspace,
    };
    let way = beyond::way(
        &country,
        &from,
        &|p| hex_on(map, &frame, p).is_some(),
        &|p| hex_on(map, &frame, p).is_some_and(|h| reached.holds(cut.map, h)),
        &|p| {
            neighbours
                .iter()
                .any(|(k, m, frame)| hex_on(m, frame, p).is_some_and(|h| reached.holds(*k, h)))
        },
    );
    match way {
        Ok(beyond::Way::Round(_)) => match shut_door(mir, maps, cut) {
            Some(why) => Beyond::No(why),
            None => Beyond::Leads,
        },
        Ok(beyond::Way::Inside) => Beyond::No(
            "the source joins it inside the window (a slope or a thing shuts it here)".to_owned(),
        ),
        Ok(beyond::Way::Past(things)) => Beyond::No(format!(
            "the source leads to it only past {}",
            things.into_iter().collect::<Vec<_>>().join(", ")
        )),
        Ok(beyond::Way::Nowhere) => {
            Beyond::No("the source's navmesh leads from it to no ground that is reached".to_owned())
        }
        Ok(beyond::Way::NoMesh) => Beyond::No("the source has no navmesh under it".to_owned()),
        Err(e) => Beyond::No(format!("the source's navmesh is not readable: {e}")),
    }
}

/// The trigger volumes of a map among `references`. A script holder placed
/// as an object is none.
fn map_triggers(
    map: &MapRun,
    built: &Ground,
    references: &[mir::Reference],
    frame: &map_builder::walk::Frame,
) -> Vec<crate::placements::TriggerSpot> {
    let surfaces = every_surface(map);
    crate::placements::trigger_spots(references, frame, |r| {
        trigger_elevation(map, &built.walkable, surfaces.as_ref(), frame, r)
    })
    .into_iter()
    .filter(|t| !built.placed.contains(&t.reference))
    .collect()
}

/// The trigger volumes that matter for a landing near a reference.
struct LandingVolumes {
    /// Those the reference lies in: a story that takes note of a traveller
    /// at his landing does it with one of them.
    around: Vec<crate::placements::TriggerSpot>,
    /// Those neither it nor the nearest hex lies in: a landing moved into
    /// one would set off what the source does not.
    other: Vec<crate::placements::TriggerSpot>,
}

impl LandingVolumes {
    /// Whether a landing on `hex` lies in every volume the reference lies
    /// in, and in none it has nothing to do with.
    fn keep(&self, hex: i32) -> bool {
        self.around.iter().all(|v| covers(v, hex)) && !self.other.iter().any(|v| covers(v, hex))
    }
}

/// The [`LandingVolumes`] of a map for a landing at `reference`, when the
/// nearest hex the player can be put down on is `nearest`.
fn volumes_beside(
    map: &MapRun,
    built: &Ground,
    frame: &map_builder::walk::Frame,
    reference: &mir::Reference,
    nearest: i32,
) -> LandingVolumes {
    let [x, y, _] = reference.transform.position;
    let spot = frame.hex_of_source(f64::from(x), f64::from(y));
    let elevation = marker_elevation(map, reference);
    let mut volumes = map_triggers(map, built, &map.references, frame);
    volumes.retain(|v| v.elevation == elevation);
    let (around, mut other): (Vec<_>, Vec<_>) = volumes
        .into_iter()
        .partition(|v| spot.is_some_and(|hex| covers(v, hex)));
    other.retain(|v| !covers(v, nearest));
    LandingVolumes { around, other }
}

/// Whether a trigger volume covers `hex`: within its radius and, for a box,
/// between its sides. One of unknown size covers nothing.
fn covers(volume: &crate::placements::TriggerSpot, hex: i32) -> bool {
    volume.radius.is_some_and(|radius| {
        vault_formats::HexGrid::lattice_distance(volume.hex, hex).is_ok_and(|d| d <= radius as i32)
    }) && volume.sides.as_ref().is_none_or(|sides| sides.covers(hex))
}

/// The walkable hexes of an elevation the player can be put down on without
/// being shut in: those joined to the map's entry, or, on an elevation
/// without it, those of a piece that is at least half of its ground.
fn joined_ground(walkable: &[bool], entry: Option<i32>) -> BTreeSet<i32> {
    // As the engine walks: nobody goes on from a map's outermost hexes.
    let pieces = map_builder::islands::components(|h| walkable[h as usize]);
    let piece = match entry {
        Some(hex) => pieces.of(hex),
        None => {
            let total: usize = pieces.sizes().iter().sum();
            pieces.sizes().iter().position(|size| size * 2 >= total)
        }
    };
    piece.map_or_else(BTreeSet::new, |id| pieces.members(id).collect())
}

/// The elevation a reference that became no object would stand on: the
/// highest run of `map` that took it (a level's run takes its own
/// references, the ground level takes every one), else the run whose
/// interior band holds it ([`trigger_elevation`]).
fn marker_elevation(map: &MapRun, reference: &mir::Reference) -> u8 {
    // Every storey of an interior holds all of its references: the storey
    // is the one whose floor the marker stands on.
    if map.interior.is_some() && map.runs.len() > 1 {
        return reference_elevation(map, reference);
    }
    map.runs
        .iter()
        .filter(|run| run.references.iter().any(|r| r.form == reference.form))
        .map(|run| run.elevation)
        .max()
        .unwrap_or_else(|| reference_elevation(map, reference))
}

/// The elevations of a built map somebody gets to: the entrance's, and each
/// one a door or a stair leads from.
fn joined_elevations(entrance: u8, links: &[map_builder::LinkReport]) -> BTreeSet<u8> {
    std::iter::once(entrance)
        .chain(links.iter().map(|l| l.elevation))
        .collect()
}

/// The surfaces of an exterior split into levels, per run, without those of
/// an elevation not in `joined` (as a person is never left on one); `None`
/// for a map of one level and for an interior.
fn exterior_surfaces(
    map: &MapRun,
    joined: &BTreeSet<u8>,
) -> Option<map_builder::levels::LevelGeometry> {
    if map.interior.is_some() || map.runs.len() < 2 {
        return None;
    }
    let levels: Vec<_> = map
        .runs
        .iter()
        .map(|run| {
            run.level
                .as_ref()
                .filter(|_| joined.contains(&run.elevation))
        })
        .collect();
    map_builder::levels::LevelGeometry::new(&map.cells, &levels)
}

/// [`exterior_surfaces`] of all its elevations.
fn every_surface(map: &MapRun) -> Option<map_builder::levels::LevelGeometry> {
    exterior_surfaces(map, &map.runs.iter().map(|run| run.elevation).collect())
}

/// The elevation of an exterior map a point outside its window belongs on
/// (contracts 14.74): the one whose surface it stands on, by the rule that
/// places people (`LevelGeometry::elevation_toward`); 0 on a map of one
/// level.
fn outside_elevation(
    map: &MapRun,
    surfaces: Option<&map_builder::levels::LevelGeometry>,
    position: [f32; 3],
) -> u8 {
    surfaces
        .and_then(|s| s.elevation_toward(position))
        .and_then(|run| map.runs.get(run))
        .map_or(0, |run| run.elevation)
}

/// The worldspace record of an exterior map's cells.
fn worldspace_form(cells: &[CellDoc]) -> Option<mir::FormKey> {
    cells.iter().find_map(|c| match &c.location {
        mir::CellLocation::Exterior {
            worldspace_form, ..
        } => Some(worldspace_form.clone()),
        mir::CellLocation::Interior => None,
    })
}

/// The doors of a built map that lead to another map of the layer (its
/// links) or to a stub (its exits), for `map-sim.json`.
fn exits_of(built: &map_builder::BuiltMap) -> Vec<crate::placements::ExitFact> {
    let stem_of = |file: &str| {
        file.trim_start_matches("maps/")
            .trim_end_matches(".map")
            .to_owned()
    };
    let mut out: Vec<crate::placements::ExitFact> = built
        .links
        .iter()
        .filter(|l| l.kind == map_builder::LinkKind::Door)
        .filter_map(|l| {
            Some(crate::placements::ExitFact {
                door: l.from.clone(),
                elevation: l.elevation,
                hex: l.door_hex?,
                to: stem_of(&l.to_file),
                grids: l.grid_hexes.clone(),
            })
        })
        .collect();
    for exit in &built.report.exits {
        let elevation = built
            .objects
            .iter()
            .find(|o| o.reference == exit.door)
            .map_or(built.entrance_elevation, |o| o.elevation);
        out.push(crate::placements::ExitFact {
            door: exit.door.clone(),
            elevation,
            hex: exit.door_hex,
            to: stem_of(&exit.stub_file),
            grids: exit.grid_hexes.clone(),
        });
    }
    out
}

/// The stairs of a built map with an end on one of the `further` maps (their
/// files), as exits: the nearest a watched person can walk to on the way.
fn stairs_off(
    built: &map_builder::BuiltMap,
    further: &BTreeSet<String>,
) -> Vec<crate::placements::ExitFact> {
    built
        .links
        .iter()
        .filter(|l| l.kind == map_builder::LinkKind::Stairs && l.to_file != built.file)
        .filter(|l| further.contains(&built.file) || further.contains(&l.to_file))
        .filter_map(|l| {
            Some(crate::placements::ExitFact {
                door: l.from.clone(),
                elevation: l.elevation,
                hex: *l.grid_hexes.first()?,
                to: l
                    .to_file
                    .trim_start_matches("maps/")
                    .trim_end_matches(".map")
                    .to_owned(),
                grids: Vec::new(),
            })
        })
        .collect()
}

/// One candidate elevation for [`pick_trigger_elevation`].
struct TriggerBand {
    elevation: u8,
    /// Vertical span `[lo, hi]` that belongs to this elevation (for an
    /// interior: the slice cut `[floor_z + floor_band[0], floor_z + cut_height]`;
    /// for a multi-level exterior: `None` unless the level has a known height).
    span: Option<[f32; 2]>,
    floor_z: Option<f32>,
    /// Whether this elevation is already known to hold the reference (a
    /// multi-level exterior level run).
    holds_ref: bool,
    walkable_in_radius: bool,
    walkable_at_center: bool,
    /// How many hexes there are on which somebody stands in the volume: it
    /// covers them, they are walkable here, and their ground lies at the
    /// volume's height. 0 also where no ground's height is known.
    stood_in: usize,
    /// The same whether the hexes are walkable or not: the volume in a
    /// doorway whose door is shut has nobody standing in it, but a floor.
    ground_in: usize,
}

/// How far a body reaches up from the ground it stands on, in source units.
const BODY_HEIGHT: f32 = 128.0;

/// Chooses the elevation a trigger volume fires on: the one with the most
/// hexes to stand on inside the volume (contracts 14.192). When no
/// elevation has any: among elevations where at
/// least one hex inside the trigger's footprint is walkable (so a trigger
/// never lands on an elevation where nothing can walk into it), the one with
/// the most hexes of ground inside the volume (with as many, the one whose
/// floor lies nearest the volume's lower edge), then the one whose
/// vertical span overlaps or lies nearest the trigger's vertical bounds
/// `[z - half_z, z + half_z]`, preferring walkable center, then nearest floor
/// height, then lowest elevation.
fn pick_trigger_elevation(bands: &[TriggerBand], z: f32, half_z: f32) -> u8 {
    let trig_lo = z - half_z;
    let trig_hi = z + half_z;
    bands
        .iter()
        .min_by(|a, b| {
            let span_dist = |b: &TriggerBand| -> f32 {
                match b.span {
                    Some([lo, hi]) => {
                        if trig_hi < lo {
                            lo - trig_hi
                        } else if trig_lo > hi {
                            trig_lo - hi
                        } else {
                            0.0
                        }
                    }
                    None => {
                        if b.holds_ref {
                            0.0
                        } else {
                            1.0
                        }
                    }
                }
            };
            let floor_dist =
                |b: &TriggerBand| -> f32 { b.floor_z.map_or(f32::INFINITY, |fz| (z - fz).abs()) };
            // A volume stands on the floor at its lower edge.
            let foot_dist = |b: &TriggerBand| -> f32 {
                let floor = b.floor_z.filter(|_| b.ground_in > 0);
                floor.map_or(f32::INFINITY, |fz| (trig_lo - fz).abs())
            };
            b.stood_in
                .cmp(&a.stood_in)
                .then_with(|| (!a.walkable_in_radius).cmp(&(!b.walkable_in_radius)))
                .then_with(|| b.ground_in.cmp(&a.ground_in))
                .then_with(|| foot_dist(a).total_cmp(&foot_dist(b)))
                .then_with(|| span_dist(a).total_cmp(&span_dist(b)))
                .then_with(|| (!a.walkable_at_center).cmp(&(!b.walkable_at_center)))
                .then_with(|| floor_dist(a).total_cmp(&floor_dist(b)))
                .then_with(|| a.elevation.cmp(&b.elevation))
        })
        .map_or(0, |b| b.elevation)
}

/// The elevation of `map` a trigger volume fires on: checks the built
/// walkability under the trigger's footprint and each elevation's vertical
/// slice span (expanding by the trigger box's vertical half-extent), never
/// falling back blindly to elevation 0 when a tall volume's centre lies above
/// `InteriorBuild::above`. With it the elevations people stand in it on,
/// each with its hexes, when there are several.
fn trigger_elevation(
    map: &MapRun,
    walkable: &[Vec<bool>],
    surfaces: Option<&map_builder::levels::LevelGeometry>,
    frame: &map_builder::walk::Frame,
    reference: &mir::Reference,
) -> (u8, Vec<(u8, u32)>) {
    if map.runs.len() <= 1 {
        return (map.runs.first().map_or(0, |r| r.elevation), Vec::new());
    }
    let [x, y, z] = reference.transform.position;
    let center = frame.hex_of_source(f64::from(x), f64::from(y));
    let bounds = crate::placements::trigger_bounds(reference);
    let half_z = bounds.map_or(0.0, |b| {
        let hz = if b.shape == "sphere" {
            b.half[0]
        } else {
            b.half[2]
        };
        (hz * reference.transform.scale).abs()
    });
    let radius = bounds
        .and_then(|b| {
            crate::placements::project_trigger(
                frame,
                [x, y],
                reference.transform.rotation[2],
                reference.transform.scale,
                b,
            )
        })
        .map(|r| r.min(32) as i32)
        .unwrap_or(0);
    let footprint: Vec<i32> = match center {
        Some(c) => {
            let mut visited = BTreeSet::from([c]);
            let mut frontier = vec![c];
            for _ in 0..radius {
                let mut next = Vec::new();
                for h in frontier {
                    for n in map_builder::walk::neighbours(h) {
                        if visited.insert(n) {
                            next.push(n);
                        }
                    }
                }
                frontier = next;
            }
            visited.into_iter().collect()
        }
        None => Vec::new(),
    };
    let sides = bounds.and_then(|b| {
        crate::placements::project_box(
            frame,
            [x, y],
            reference.transform.rotation[2],
            reference.transform.scale,
            b,
        )
    });
    // The hexes it covers, each with the source's place of its centre.
    let covered: Vec<(i32, [f32; 2])> = footprint
        .iter()
        .filter(|h| sides.as_ref().is_none_or(|s| s.covers(**h)))
        .filter_map(|h| {
            let at = frame.source_of_tile(frame.hex_centre_tile(*h)?);
            Some((*h, at.map(|v| v as f32)))
        })
        .collect();
    let at_its_height = |ground: f32| ground >= z - half_z - BODY_HEIGHT && ground <= z + half_z;
    let bands: Vec<TriggerBand> = map
        .runs
        .iter()
        .enumerate()
        .map(|(index, run)| {
            let mask = walkable.get(run.elevation as usize);
            let walkable_at_center = center
                .and_then(|c| mask.and_then(|m| m.get(c as usize).copied()))
                .unwrap_or(false);
            let walkable_in_radius = walkable_at_center
                || mask.is_some_and(|m| {
                    footprint
                        .iter()
                        .any(|&h| m.get(h as usize).copied().unwrap_or(false))
                });
            let (span, floor_z) = if let Some(cut) = &run.slicer_config.interior {
                let fz = run
                    .interior
                    .as_ref()
                    .map_or(cut.floor_z, |i| i.floor_z_at(x, y));
                let lo = fz + cut.floor_band[0];
                let hi = fz + cut.cut_height;
                (Some([lo, hi]), Some(fz))
            } else if let Some(band) = &run.interior {
                (Some(band.band_at(x, y)), Some(band.floor_z_at(x, y)))
            } else if let Terrain::Blank(mz) = run.terrain {
                (None, Some(mz))
            } else {
                (None, None)
            };
            let grounds: Vec<i32> = covered
                .iter()
                .filter(|(_, [x, y])| match (surfaces, &run.interior) {
                    (Some(s), _) => s.heights_at(index, *x, *y).any(at_its_height),
                    (None, Some(floor)) => at_its_height(floor.floor_z_at(*x, *y)),
                    (None, None) => false,
                })
                .map(|(h, _)| *h)
                .collect();
            let stood_in = grounds
                .iter()
                .filter(|h| mask.is_some_and(|m| m.get(**h as usize) == Some(&true)))
                .count();
            let holds_ref =
                run.elevation > 0 && run.references.iter().any(|r| r.form == reference.form);
            TriggerBand {
                elevation: run.elevation,
                span,
                floor_z,
                holds_ref,
                walkable_in_radius,
                walkable_at_center,
                stood_in,
                ground_in: grounds.len(),
            }
        })
        .collect();
    let mut storeys: Vec<(u8, u32)> = bands
        .iter()
        .filter(|b| b.stood_in > 0)
        .map(|b| (b.elevation, u32::try_from(b.stood_in).unwrap_or(u32::MAX)))
        .collect();
    if storeys.len() < 2 {
        storeys.clear();
    }
    (pick_trigger_elevation(&bands, z, half_z), storeys)
}

/// Spec 7.6: a hidden copy of every named actor on each other map of the
/// layer one of its AI packages has a location on. The actor's packages
/// come from the MIR (`Records::actor_packages`, `Records::package`); a
/// package location is understood when it is a reference (type 0, the
/// copy stands near it), a cell (type 1, the copy stands near the centre
/// of the map built from that cell) or the actor's own linked reference
/// (type 6, near that reference); "near the editor location" (3) is the
/// actor's own place, so it leads nowhere. One copy per actor and map,
/// from the first package in the actor's list that leads there, and none
/// on a map that already places a reference to the actor. The copy shares
/// the original's sprite set, name and figures, is hidden
/// (`CritterPlacement::hidden`) and is placed by the builder on the
/// nearest walkable hex to the location, clear of every link's keep-clear
/// hexes, on the storey of the location's reference
/// (`CritterPlacement::z`, its height).
///
/// An actor whose own cell no map of the layer builds (a cell the MIR holds,
/// such as an interior the layer leaves out) gets a copy the same way on
/// each map its packages lead to, when its reference is persistent and
/// named and no map places the actor: it has no original on the layer, so
/// it shows only while a package puts it on a copy's map (spec 7.6). Its
/// figure is placed as the map's own people are (`map::critter_inputs_into`,
/// into the layer's shared sprite sets). Returns the notes for the report.
/// A scripted cross-map move found in script source (`add_presence_copies`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ScriptMove {
    MoveTo(String),
    AddPackage(String),
}

/// Scans ObScript source text for `<actor>.MoveTo <target>` and
/// `<actor>.AddScriptPackage <pkg>` statements (case-insensitive, skipping
/// `;` comments). Returns `(actor_token_lowercase, ScriptMove)` pairs.
fn script_actor_moves(source: &str) -> Vec<(String, ScriptMove)> {
    let mut out = Vec::new();
    for raw in source.lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line
            .split(|c: char| c.is_ascii_whitespace() || c == '(' || c == ')' || c == ',')
            .filter(|t| !t.is_empty())
            .collect();
        for i in 0..tokens.len() {
            let tok = tokens[i];
            let Some((actor, method)) = tok.split_once('.') else {
                continue;
            };
            if actor.is_empty()
                || !actor
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                continue;
            }
            let Some(&arg) = tokens.get(i + 1) else {
                continue;
            };
            if arg.is_empty() || !arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            if method.eq_ignore_ascii_case("moveto") {
                out.push((
                    actor.to_ascii_lowercase(),
                    ScriptMove::MoveTo(arg.to_ascii_lowercase()),
                ));
            } else if method.eq_ignore_ascii_case("addscriptpackage") {
                out.push((
                    actor.to_ascii_lowercase(),
                    ScriptMove::AddPackage(arg.to_ascii_lowercase()),
                ));
            }
        }
    }
    out
}

/// Everything the source texts move by name, wherever to (lowercase editor
/// ids): it does not stay where it is placed.
fn moved_by_name(sources: &[String]) -> BTreeSet<String> {
    let moves = sources.iter().flat_map(|src| script_actor_moves(src));
    moves
        .filter(|(_, mv)| matches!(mv, ScriptMove::MoveTo(_)))
        .map(|(who, _)| who)
        .collect()
}

/// The placed reference a package is about when it names no place: the
/// target of a package without any location of its own (somebody sent to
/// talk to a person, say). `None` for a package that names a place.
fn target_alone(row: &mir::PackageRow) -> Option<&mir::FormKey> {
    /// "Near where he stands", the one location that is no place.
    const NEAR_CURRENT: i32 = 2;
    let mut places = [&row.location, &row.location2].into_iter().flatten();
    if places.any(|l| l.location_type != NEAR_CURRENT) {
        return None;
    }
    let target = row.target.as_ref().filter(|t| t.target_type == 0)?;
    target.form.as_ref()
}

/// Whether a placed actor's presence copies are made: always when it is
/// shown; when it is written hidden (it starts disabled), only when
/// something can show it later: a script or a quest target names it, a
/// reference links to it, or it is in an enable group (`reasons`, from
/// [`mir::Records::referenced_ref_reasons`]). One nothing names never
/// appears, so neither do its copies (Wave N+9, `layer-18`).
fn copies_allowed(hidden: bool, reasons: Option<&BTreeSet<mir::RefReason>>) -> bool {
    use mir::RefReason as R;
    !hidden
        || reasons.is_some_and(|r| {
            r.iter().any(|reason| {
                matches!(
                    reason,
                    R::Script | R::QuestTarget | R::LinkedRef | R::EnableParent | R::EnableChild
                )
            })
        })
}

/// Where a reference stands: its map and position, and whether that map's
/// window holds it.
type Standing = ((usize, [f32; 3]), bool);

/// Whether a reference stands on a map: always indoors; outdoors, inside
/// the map's window. A worldspace's persistent references are all in one
/// cell, which every map of that worldspace carries.
fn standing_inside(map: &MapRun, r: &mir::Reference) -> bool {
    let [x, y, _] = r.transform.position;
    let w = &map.window;
    map.cells.iter().all(|c| c.is_interior()) || in_window([w.x_west, w.y_north], w.size, [x, y])
}

/// Whether a source position lies in the square window of edge `size` whose
/// north-west corner is `corner` (north is up: `y` falls southwards).
fn in_window(corner: [f32; 2], size: f32, at: [f32; 2]) -> bool {
    (corner[0]..=corner[0] + size).contains(&at[0])
        && (corner[1] - size..=corner[1]).contains(&at[1])
}

/// Keeps where a reference stands: the first map whose window holds it,
/// else the first map that carries it.
fn keep_standing(
    known: &mut BTreeMap<String, Standing>,
    key: String,
    at: (usize, [f32; 3]),
    inside: bool,
) {
    match known.entry(key) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert((at, inside));
        }
        std::collections::btree_map::Entry::Occupied(mut slot) => {
            if inside && !slot.get().1 {
                slot.insert((at, inside));
            }
        }
    }
}

/// A copy a script asks for: the critter it names, moved to a place of
/// another map.
struct ScriptCopy {
    critter: map_builder::CritterPlacement,
    dest: usize,
    place: Place,
}

/// Who gets a presence copy where (contracts 14.30). The packages of a base
/// are every reference's, so their copies are kept by base: one per map, or
/// a crowd of one base would stand there once per member. A script moves the
/// one reference it names, so its copies are kept by reference, whatever
/// other references of the base stand on the map.
#[derive(Default)]
struct CopyBook {
    /// The package-driven copies, by base and map.
    by_base: BTreeSet<(String, usize)>,
    /// Every copy, by reference and map.
    by_reference: BTreeSet<(String, usize)>,
    /// The references scripts move to another map, by base.
    movers: BTreeMap<String, BTreeSet<String>>,
}

impl CopyBook {
    /// A script moves `reference` of `base` to another map.
    fn names(&mut self, base: &str, reference: &str) {
        self.movers
            .entry(base.to_owned())
            .or_default()
            .insert(reference.to_owned());
    }

    /// Whether a package of `base` gives `reference` a copy on map `dest`:
    /// the first of the base to ask. When scripts move some references of
    /// the base, only those ask: the person of the story follows its
    /// packages too, not a namesake.
    fn for_package(&mut self, base: &str, reference: &str, dest: usize) -> bool {
        if self
            .movers
            .get(base)
            .is_some_and(|movers| !movers.contains(reference))
            || !self.by_base.insert((base.to_owned(), dest))
        {
            return false;
        }
        self.by_reference.insert((reference.to_owned(), dest))
    }

    /// Whether a script gives `reference` a copy on map `dest`: one, unless
    /// a package gave it one there.
    fn for_script(&mut self, reference: &str, dest: usize) -> bool {
        self.by_reference.insert((reference.to_owned(), dest))
    }
}

/// The copies made so far, each on its map. The first place asked for a copy
/// is its place; one outside the map's window gives way to the next one asked
/// for that is inside (contracts 14.61). A copy with no place inside stays
/// where it is, and the map stage reports that it does not place it.
#[derive(Default)]
struct Copies {
    list: Vec<(usize, map_builder::CritterPlacement)>,
    /// The entries of `list` that stand outside, by reference and map.
    outside: BTreeMap<(String, usize), usize>,
}

impl Copies {
    fn add(&mut self, dest: usize, copy: map_builder::CritterPlacement, inside: bool) {
        if !inside && let Some(of) = &copy.presence_of {
            self.outside.insert((of.clone(), dest), self.list.len());
        }
        self.list.push((dest, copy));
    }

    /// `place` for the copy of `reference` on map `dest`, when that copy
    /// stands outside and `place` is inside.
    fn move_in(&mut self, reference: &str, dest: usize, place: Place) {
        if place.inside
            && let Some(i) = self.outside.remove(&(reference.to_owned(), dest))
        {
            let copy = &mut self.list[i].1;
            copy.position = place.at;
            copy.z = place.z;
        }
    }
}

/// A place of a copy on its map, and whether the map's window holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    at: [f32; 2],
    z: Option<f32>,
    inside: bool,
}

impl Place {
    /// Where a reference stands.
    fn of(standing: &Standing) -> (usize, Self) {
        let ((map, at), inside) = *standing;
        let place = Self {
            at: [at[0], at[1]],
            z: Some(at[2]),
            inside,
        };
        (map, place)
    }

    /// A place that is on the map by itself: its middle, or the actor's own.
    fn on_map(at: [f32; 2], z: Option<f32>) -> Self {
        Self {
            at,
            z,
            inside: true,
        }
    }
}

/// Where a location can be found.
struct Standings {
    /// A reference's map and position.
    ref_at: BTreeMap<String, Standing>,
    /// A cell's map.
    cell_at: BTreeMap<String, usize>,
    /// A reference's map and position by its editor id, lowercase.
    ref_by_edid: BTreeMap<String, Standing>,
}

impl Standings {
    fn read(plan: &Plan) -> Self {
        let mut out = Self {
            ref_at: BTreeMap::new(),
            cell_at: BTreeMap::new(),
            ref_by_edid: BTreeMap::new(),
        };
        for (m, map) in plan.maps.iter().enumerate() {
            for cell in &map.cells {
                out.cell_at.entry(cell.form.to_string()).or_insert(m);
                for r in &cell.references {
                    let key = r.form.to_string();
                    // A hub's references are on the pocket owning their level;
                    // a district's references are on the district owning their XY.
                    if map.hub.as_ref().is_some_and(|h| !h.owns(&key)) || !district_owns_ref(map, r)
                    {
                        continue;
                    }
                    let inside = standing_inside(map, r);
                    let at = (m, r.transform.position);
                    if let Some(edid) = r.editor_id.as_deref() {
                        let edid = edid.to_ascii_lowercase();
                        keep_standing(&mut out.ref_by_edid, edid, at, inside);
                    }
                    keep_standing(&mut out.ref_at, key, at, inside);
                }
            }
        }
        out
    }
}

/// Whether a reference stands in the part of a worldspace a map is for.
fn district_owns_ref(map: &MapRun, r: &mir::Reference) -> bool {
    map.district.as_ref().is_none_or(|d| {
        let [x, y, _] = r.transform.position;
        d.split.owner_of([f64::from(x), f64::from(y)]) == Some(d.index)
    })
}

/// The hidden presence copy of `critter` on the map `stem`.
fn copy_of(
    critter: &map_builder::CritterPlacement,
    stem: &str,
    place: Place,
) -> map_builder::CritterPlacement {
    let mut copy = critter.clone();
    copy.reference = format!("{}@{stem}", critter.reference);
    copy.position = place.at;
    copy.z = place.z;
    copy.hidden = true;
    copy.presence_of = Some(critter.reference.clone());
    copy
}

/// The scripted patrols that cross maps (contracts 14.69) and the rounds from
/// town to town (14.182): their actors have a copy on every map they walk over.
struct PatrolWays {
    /// Each reference's linked reference.
    links: BTreeMap<String, mir::FormKey>,
    /// The points that run a script or say a topic.
    speaking: BTreeSet<String>,
    /// How long somebody waits at a point, in seconds.
    waits: BTreeMap<String, f64>,
}

impl PatrolWays {
    fn read(plan: &Plan, records: &mir::Records) -> Self {
        let mut links = BTreeMap::new();
        for r in plan
            .maps
            .iter()
            .flat_map(|m| &m.cells)
            .flat_map(|c| &c.references)
        {
            if let Some(to) = &r.linked_ref {
                links.entry(r.form.to_string()).or_insert(to.clone());
            }
        }
        // A MIR without the table has no point scripts either.
        let points = records.patrol_points().unwrap_or_default();
        let waits = points
            .iter()
            .map(|p| (p.reference.to_string(), p.idle_time))
            .collect();
        let speaking = points
            .into_iter()
            .filter(|p| p.script_source.is_some() || p.topic.is_some())
            .map(|p| p.reference.to_string())
            .collect();
        Self {
            links,
            speaking,
            waits,
        }
    }

    /// Where the points of a patrol package stand for an actor whose linked
    /// reference is `linked`: those of a scripted patrol ([`Self::chain`]) or
    /// of a round ([`Self::round`]). None for another package.
    fn places(
        &self,
        row: &mir::PackageRow,
        linked: Option<&mir::FormKey>,
        ref_at: &BTreeMap<String, Standing>,
    ) -> Vec<(usize, Place)> {
        let scripted = Self::start(row, linked).map(|start| self.chain(start, ref_at));
        match scripted {
            Some(places) if !places.is_empty() => places,
            _ => self.posts(row, linked, ref_at),
        }
    }

    /// Where a patrol package begins; `None` for another package.
    fn start<'a>(
        row: &'a mir::PackageRow,
        linked: Option<&'a mir::FormKey>,
    ) -> Option<&'a mir::FormKey> {
        let kind = row.package_type.map(transpile::ir::PackageKind::from_code);
        if kind != Some(transpile::ir::PackageKind::Patrol) {
            return None;
        }
        match &row.location {
            Some(l) if l.location_type == 0 => l.form.as_ref(),
            _ => linked,
        }
    }

    /// The posts of a package that is a round at any time; none for another.
    fn posts(
        &self,
        row: &mir::PackageRow,
        linked: Option<&mir::FormKey>,
        ref_at: &BTreeMap<String, Standing>,
    ) -> Vec<(usize, Place)> {
        let always = row.conditions.is_empty()
            && row.patrol_repeats != Some(false)
            && row
                .schedule
                .as_ref()
                .is_none_or(|s| s.hour < 0 && s.day_of_week < 0 && s.month < 0 && s.date == 0);
        let start = Self::start(row, linked).filter(|_| always);
        start.map_or_else(Vec::new, |start| self.round(start, ref_at))
    }

    /// The posts of a round from town to town (contracts 14.182): the closed
    /// chain from `start` has one post on each of its maps, a stay at every
    /// one, and no script. None for any other chain.
    fn round(
        &self,
        start: &mir::FormKey,
        ref_at: &BTreeMap<String, Standing>,
    ) -> Vec<(usize, Place)> {
        let next = |r: &mir::FormKey| self.links.get(&r.to_string()).cloned();
        let (chain, _) = transpile::packages::patrol_chain(start, next);
        let closed = chain.last().and_then(next).as_ref() == Some(start);
        let silent = !chain.iter().any(|r| self.speaking.contains(&r.to_string()));
        let posts: Option<Vec<(usize, Place)>> = chain
            .iter()
            .map(|r| ref_at.get(&r.to_string()).map(Place::of))
            .collect();
        let Some(posts) = posts.filter(|_| closed && silent) else {
            return Vec::new();
        };
        let wait = |r: &mir::FormKey| self.waits.get(&r.to_string()).copied().unwrap_or(0.0);
        let stops: Vec<(usize, f64)> = posts
            .iter()
            .zip(&chain)
            .map(|((m, _), r)| (*m, wait(r)))
            .collect();
        match transpile::patrol_rounds::is_round(&stops) {
            true => posts,
            false => Vec::new(),
        }
    }

    /// Where the points of the chain from `start` stand, in its order; none
    /// for a chain on one map and for one without a script.
    fn chain(
        &self,
        start: &mir::FormKey,
        ref_at: &BTreeMap<String, Standing>,
    ) -> Vec<(usize, Place)> {
        let (chain, _) =
            transpile::packages::patrol_chain(start, |r| self.links.get(&r.to_string()).cloned());
        if !chain.iter().any(|r| self.speaking.contains(&r.to_string())) {
            return Vec::new();
        }
        let places: Vec<(usize, Place)> = chain
            .iter()
            .filter_map(|r| ref_at.get(&r.to_string()).map(Place::of))
            .collect();
        let maps: BTreeSet<usize> = places.iter().map(|(m, _)| *m).collect();
        if maps.len() < 2 { Vec::new() } else { places }
    }
}

/// The people of the plan who go a round from town to town (contracts
/// 14.182).
fn going_rounds(
    plan: &Plan,
    records: Option<&mir::Records>,
) -> Result<BTreeSet<String>, ConvertError> {
    let Some(records) = records else {
        return Ok(BTreeSet::new());
    };
    let ways = PatrolWays::read(plan, records);
    let standings = Standings::read(plan);
    let people: BTreeSet<&str> = plan
        .maps
        .iter()
        .flat_map(|m| &m.critters)
        .filter(|c| c.presence_of.is_some() && !c.dead)
        .map(person_of)
        .collect();
    let mut out = BTreeSet::new();
    for person in records.placed_people().map_err(stage)? {
        let who = person.form.to_string();
        let Some(base) = person.base.filter(|_| people.contains(who.as_str())) else {
            continue;
        };
        for key in records.actor_packages(&base).map_err(stage)? {
            let Some(row) = records.package(&key).map_err(stage)? else {
                continue;
            };
            let linked = ways.links.get(&who);
            if !ways.posts(&row, linked, &standings.ref_at).is_empty() {
                out.insert(who);
                break;
            }
        }
    }
    Ok(out)
}

/// Gives each exterior the people who stand just beyond its window and in
/// no other ([`edge::choose`]), their position drawn in to the edge; the
/// builder finds them their hex ([`map_builder::edge`]). Who starts
/// switched off for good is listed as skipped.
fn add_edge_people(records: &mir::Records, maps: &mut [MapRun]) -> Result<(), ConvertError> {
    let reasons: BTreeMap<String, BTreeSet<mir::RefReason>> = records
        .referenced_ref_reasons()
        .map_err(stage)?
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    // Exteriors only: an interior's cells are its own, whole.
    let outside: Vec<usize> = (0..maps.len())
        .filter(|m| maps[*m].interior.is_none())
        .collect();
    let views: Vec<edge::View<'_>> = outside.iter().map(|m| edge_view(&maps[*m])).collect();
    let choice = edge::choose(&views, &reasons);
    for ((m, people), never) in outside.into_iter().zip(choice.maps).zip(choice.never) {
        let map = &mut maps[m];
        for one in people {
            map.build_options
                .edge_people
                .push(map_builder::edge::EdgePerson {
                    reference: one.reference.form.to_string(),
                    at: one.at,
                });
            map.references.push(one.reference);
        }
        map.people_skipped
            .extend(never.into_iter().map(|reference| PersonSkip {
                name: "somebody beyond the edge".to_owned(),
                reference,
                reason: "never switched on in the source".to_owned(),
            }));
    }
    Ok(())
}

/// What an exterior shows of itself to those beyond its window.
fn edge_view(map: &MapRun) -> edge::View<'_> {
    edge::View {
        window: map.window,
        units_per_hex: map.readability.units_per_hex,
        cells: &map.cells,
        takes: map.district.as_ref().is_none_or(|d| d.index == 0)
            && map
                .hub
                .as_ref()
                .is_none_or(|h| h.level.is_none_or(|l| l == h.lowest)),
    }
}

/// Where the links of the layer set the player down, by map, each with the
/// place the source has for it (contracts 14.109).
fn landings(maps: &[MapRun], built: &[map_builder::BuiltMap]) -> Vec<Vec<arrivals::Landing>> {
    let points: BTreeMap<String, [f32; 3]> = maps
        .iter()
        .flat_map(|map| map.cells.iter().flat_map(|cell| &cell.references))
        .filter_map(|r| Some((r.form.to_string(), r.teleport.as_ref()?.position)))
        .collect();
    maps.iter()
        .zip(built)
        .map(|(map, target)| {
            let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) else {
                return Vec::new();
            };
            built
                .iter()
                .flat_map(|b| &b.links)
                .filter(|l| l.to_file == target.file)
                .filter_map(|l| {
                    let at = *points.get(&l.from)?;
                    Some(arrivals::Landing {
                        elevation: l.to_elevation,
                        hex: l.to_hex,
                        source: frame.hex_of_source(f64::from(at[0]), f64::from(at[1]))?,
                        at,
                    })
                })
                .collect()
        })
        .collect()
}

/// The trigger boxes that reach into each map from outside every window
/// (contracts 14.108), by map; none for an interior.
fn boxes_from_outside(maps: &[MapRun]) -> Vec<Vec<boxes::Reaching>> {
    let mut out = vec![Vec::new(); maps.len()];
    let (at, views): (Vec<usize>, Vec<_>) = maps
        .iter()
        .enumerate()
        .filter(|(_, map)| map.interior.is_none())
        .filter_map(|(m, map)| {
            let frame = map_builder::walk::Frame::new(&map.window, &map.projection).ok()?;
            Some((m, (edge_view(map), frame)))
        })
        .unzip();
    for (m, list) in at.into_iter().zip(boxes::reaching(&views)) {
        out[m] = list;
    }
    out
}

/// Someone no map holds and where scripts move them: the cell, the
/// reference, and per map one place and the texts that make the move.
type Fetched = (
    CellDoc,
    mir::Reference,
    BTreeMap<usize, (Place, BTreeSet<String>)>,
);

/// The MIR's cells `has` does not know, sorted: those no map of the layer
/// builds.
fn cells_without(mir: &Mir, has: impl Fn(&str) -> bool) -> Result<Vec<CellDoc>, ConvertError> {
    let mut away: Vec<CellDoc> = Vec::new();
    let interiors: Vec<mir::FormKey> = mir.interiors().map(|e| e.form.clone()).collect();
    for form in interiors {
        if !has(&form.to_string())
            && let Some(doc) = mir.interior_by_form(&form).map_err(stage)?
        {
            away.push(doc);
        }
    }
    let exteriors: Vec<mir::CellKey> = mir.cells().collect();
    for key in exteriors {
        if let Some(doc) = mir.cell(&key.worldspace, key.x, key.y).map_err(stage)?
            && !has(&doc.form.to_string())
        {
            away.push(doc);
        }
    }
    away.sort_by_key(|c| c.form.to_string());
    Ok(away)
}

/// What [`crate::fetched::read`] needs to say whom scripts move where: the
/// references of `cells`, the scripts, and the people the records have in
/// `rooms`, who are the second result.
fn move_facts<'a>(
    records: &mir::Records,
    cells: impl Iterator<Item = &'a CellDoc>,
    rooms: &[String],
) -> Result<(crate::fetched::Facts, BTreeSet<String>), ConvertError> {
    let mut facts = crate::fetched::Facts::default();
    let mut scripts: BTreeMap<String, Option<String>> = BTreeMap::new();
    for r in cells.flat_map(|c| &c.references) {
        let form = r.form.to_string();
        if let Some(name) = &r.editor_id {
            let name = name.to_ascii_lowercase();
            facts.by_name.entry(name).or_insert_with(|| form.clone());
        }
        if let Some(to) = &r.linked_ref {
            facts.linked.insert(form.clone(), to.to_string());
        }
        let base = r.base.to_string();
        if !scripts.contains_key(&base) {
            let row = records.base_object(&r.base).map_err(stage)?;
            let script = row.and_then(|b| b.script).map(|s| s.to_string());
            scripts.insert(base.clone(), script);
        }
        if let Some(Some(script)) = scripts.get(&base) {
            facts.script_of.insert(form, script.clone());
        }
    }
    for script in records.scripts().map_err(stage)? {
        if let Some(source) = script.source {
            let form = script.form.to_string();
            let label = script.editor_id.unwrap_or_else(|| form.clone());
            facts.texts.push((Some(form), source, label));
        }
    }
    for (owner, context, source) in records.embedded_scripts().map_err(stage)? {
        facts
            .texts
            .push((None, source, format!("{owner} {context}")));
    }
    // Whom the records have, whatever the extract read.
    let mut unbuilt: BTreeSet<String> = BTreeSet::new();
    for room in rooms {
        for form in records.find_editor_id(room).map_err(stage)? {
            unbuilt.insert(form.to_string());
        }
    }
    let mut held: BTreeSet<String> = BTreeSet::new();
    for person in records.placed_people().map_err(stage)? {
        let cell = person.cell.as_ref().map(ToString::to_string);
        if person.deleted || !cell.is_some_and(|c| unbuilt.contains(&c)) {
            continue;
        }
        let form = person.form.to_string();
        if let Some(name) = person.editor_id {
            let name = name.to_ascii_lowercase();
            facts.by_name.entry(name).or_insert_with(|| form.clone());
        }
        held.insert(form);
    }
    for quest in crate::fetched::owners(&facts) {
        for form in records.find_editor_id(&quest).map_err(stage)? {
            let row = records.base_object(&form).map_err(stage)?;
            if let Some(script) = row.filter(|r| r.kind == "QUST").and_then(|r| r.script) {
                facts
                    .quest_scripts
                    .insert(quest.clone(), script.to_string());
            }
        }
    }
    Ok((facts, held))
}

/// Editor ids of the people no map places who can get a copy on one: those
/// a script moves to something in `built`, and those whose package leads
/// there (contracts 14.95). They need a figure like everybody placed.
fn ids_from_elsewhere(
    records: &mir::Records,
    built: &[CellDoc],
    away: &[CellDoc],
) -> Result<BTreeSet<String>, ConvertError> {
    let (facts, _) = move_facts(records, built.iter().chain(away), &[])?;
    let places: BTreeSet<String> = built
        .iter()
        .flat_map(|c| c.references.iter().map(|r| &r.form).chain([&c.form]))
        .map(ToString::to_string)
        .collect();
    let moved: BTreeSet<String> = crate::fetched::read(&facts)
        .moves
        .into_keys()
        .filter(|(_, target)| places.contains(target))
        .map(|(who, _)| who)
        .collect();
    let mut ids = BTreeSet::new();
    for r in away.iter().flat_map(|c| &c.references) {
        let Some(id) = &r.base_editor_id else {
            continue;
        };
        if !matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"))
            || r.flags.deleted
            || !r.flags.persistent
            || ids.contains(id)
        {
            continue;
        }
        let mut comes = moved.contains(&r.form.to_string());
        if !comes && r.base_kind.as_deref() == Some("NPC_") {
            let linked = r.linked_ref.as_ref();
            for key in records.actor_packages(&r.base).map_err(stage)? {
                let Some(row) = records.package(&key).map_err(stage)? else {
                    continue;
                };
                comes |= [&row.location, &row.location2]
                    .into_iter()
                    .flatten()
                    .filter_map(|l| match l.location_type {
                        0 | 1 => l.form.as_ref(),
                        6 => linked,
                        _ => None,
                    })
                    .any(|form| places.contains(&form.to_string()));
            }
        }
        if comes {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}

/// Editor ids of the people only scripts make on the maps that hold
/// `standing` (contracts 14.163): they need a figure like everybody placed.
fn ids_made_by_scripts(
    records: &mir::Records,
    standing: &[mir::Reference],
) -> Result<BTreeSet<String>, ConvertError> {
    let references: Vec<&mir::Reference> = standing.iter().collect();
    let mut ids = BTreeSet::new();
    for base in mir::made_by_scripts(records, &references)
        .map_err(stage)?
        .keys()
    {
        let row = records.base_object(base).map_err(stage)?;
        ids.extend(row.and_then(|b| b.editor_id));
    }
    Ok(ids)
}

/// The people no map of the layer holds whom a script's `MoveTo` brings to
/// one ([`crate::fetched`], contracts 14.95): their cell has no map (`away`),
/// or they stand outside the window of the one it has. Persistent
/// references, sorted by reference. And how many more the records have in
/// the rooms the world builds no map of (`rooms`): those the extract should
/// have read and did not, then those moved only to a place the running game
/// knows (contracts 14.103).
fn fetched_people(
    plan: &Plan,
    records: &mir::Records,
    away: &[CellDoc],
    ref_at: &BTreeMap<String, Standing>,
    rooms: &[String],
) -> Result<(Vec<Fetched>, usize, usize), ConvertError> {
    let built = || plan.maps.iter().flat_map(|m| &m.cells);
    let (facts, held) = move_facts(records, built().chain(away), rooms)?;
    let mut wanted: BTreeMap<String, BTreeMap<usize, (Place, BTreeSet<String>)>> = BTreeMap::new();
    let done = crate::fetched::read(&facts);
    for ((moved, target), texts) in done.moves {
        let homeless = ref_at.get(&moved).is_none_or(|(_, inside)| !inside);
        if !homeless || moved == target {
            continue;
        }
        let Some((dest, place)) = ref_at.get(&target).map(Place::of) else {
            continue;
        };
        if !place.inside {
            continue;
        }
        wanted
            .entry(moved)
            .or_default()
            .entry(dest)
            .or_insert((place, BTreeSet::new()))
            .1
            .extend(texts);
    }
    let elsewhere = done
        .anywhere
        .iter()
        .filter(|r| held.contains(*r) && !wanted.contains_key(*r))
        .count();
    let mut out: BTreeMap<String, Fetched> = BTreeMap::new();
    for cell in away.iter().chain(built()) {
        for r in &cell.references {
            let form = r.form.to_string();
            if !matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"))
                || r.flags.deleted
                || !r.flags.persistent
                || out.contains_key(&form)
            {
                continue;
            }
            // Whom nothing ever switches on nobody would see there.
            let shown = !r.flags.initially_disabled
                || r.enable_parent.is_some()
                || done.enabled.contains(&form);
            if let Some(dests) = wanted.remove(&form).filter(|_| shown) {
                out.insert(form, (cell.clone(), r.clone(), dests));
            }
        }
    }
    let read: BTreeSet<String> = away
        .iter()
        .flat_map(|c| &c.references)
        .map(|r| r.form.to_string())
        .collect();
    let missed = wanted
        .keys()
        .filter(|r| held.contains(*r) && !read.contains(*r))
        .count();
    Ok((out.into_values().collect(), missed, elsewhere))
}

/// The first of some names, and how many more there are.
fn first_of(names: &BTreeSet<String>) -> String {
    match (names.first(), names.len()) {
        (None, _) => "nothing".to_owned(),
        (Some(name), 1) => name.clone(),
        (Some(name), n) => format!("{name} and {} more", n - 1),
    }
}

/// Somebody a script makes, as if it stood where the first call makes it.
struct MadePerson {
    /// A reference no record has; its form names the base.
    reference: mir::Reference,
    critter: map_builder::CritterPlacement,
    creature: Option<map_builder::Creature>,
    /// The references it is made at; the first is `near`, and its map.
    at: BTreeSet<mir::FormKey>,
    near: mir::FormKey,
    map: usize,
}

/// The people scripts make on the maps of a whole-world layer (contracts
/// 14.163), sorted by base, and a line for each that has no figure.
fn made_people(
    mir: &Mir,
    records: &mir::Records,
    plan: &Plan,
    sets: &mut BTreeMap<String, usize>,
    critter_art: &mut Vec<map_builder::CritterArt>,
    logic_only: bool,
) -> Result<(Vec<MadePerson>, Vec<String>), ConvertError> {
    let mut on: BTreeMap<&mir::FormKey, usize> = BTreeMap::new();
    let mut references: Vec<&mir::Reference> = Vec::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for r in &map.references {
            on.entry(&r.form).or_insert(m);
            references.push(r);
        }
    }
    let (mut people, mut notes) = (Vec::new(), Vec::new());
    for (base, at) in mir::made_by_scripts(records, &references).map_err(stage)? {
        let Some(near) = at.first().cloned() else {
            continue;
        };
        let map = on[&near];
        let row = records.base_object(&base).map_err(stage)?;
        let row = row.expect("the base has a record");
        let name = row.editor_id.clone().unwrap_or_else(|| base.to_string());
        let kind = if row.kind == "CREA" {
            mir::RefKind::Creature
        } else {
            mir::RefKind::Npc
        };
        let reference = made_reference(kind, base, row.kind, row.editor_id);
        let drawn = plan.world && !logic_only;
        let mut creatures = BTreeMap::new();
        let sink = (drawn || logic_only).then_some(map::CreatureSink {
            mir,
            drawn,
            creatures: &mut creatures,
        });
        let (critters, _) = map::critter_inputs_into(
            &plan.maps[map].inputs,
            &[],
            std::slice::from_ref(&reference),
            sets,
            critter_art,
            sink,
            Some(records),
        )?;
        let Some(critter) = critters.into_iter().find(|c| !c.dead) else {
            notes.push(format!("{name}: a script makes it, and it has no figure"));
            continue;
        };
        people.push(MadePerson {
            creature: creatures.remove(&critter.reference),
            reference,
            critter,
            at,
            near,
            map,
        });
    }
    Ok((people, notes))
}

/// The reference of what a script makes: no record has it, and its form names
/// the base.
fn made_reference(
    kind: mir::RefKind,
    base: mir::FormKey,
    base_kind: String,
    base_editor_id: Option<String>,
) -> mir::Reference {
    mir::Reference {
        form: mir::FormKey::new(&format!("made.{}", base.plugin), base.local_id),
        editor_id: None,
        kind,
        group: mir::RefGroup::Temporary,
        base,
        base_kind: Some(base_kind),
        base_editor_id,
        model: None,
        mesh: None,
        transform: mir::Transform {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: 1.0,
        },
        flags: mir::RefFlags::default(),
        teleport: None,
        enable_parent: None,
        lock: None,
        count: None,
        linked_ref: None,
        owner: None,
        trigger_volume: false,
        primitive: None,
        armed: None,
    }
}

/// A container a script makes, and one with the same model that stands on a
/// map: its picture.
struct MadeChest {
    reference: mir::Reference,
    like: mir::Reference,
}

/// The containers scripts make (contracts 14.185), sorted by base, and a line
/// for each that looks like nothing on a map.
fn made_chests(
    records: &mir::Records,
    plan: &Plan,
) -> Result<(Vec<MadeChest>, Vec<String>), ConvertError> {
    let (mut chests, mut notes) = (Vec::new(), Vec::new());
    for base in mir::containers_by_scripts(records).map_err(stage)? {
        let row = records.base_object(&base).map_err(stage)?;
        let row = row.expect("the base has a record");
        let model = row.model.as_deref().map(str::to_ascii_lowercase);
        let like = plan.maps.iter().find_map(|map| {
            let sliced = map.runs.iter().filter_map(|run| run.sliced.as_ref());
            let boxes: BTreeSet<&str> = sliced
                .flat_map(|s| &s.placements)
                .filter(|p| p.role == map_slicer::Role::Container)
                .map(|p| p.reference.as_str())
                .collect();
            let mut same = map.references.iter().filter(|r| {
                let own = r.model.as_deref().map(str::to_ascii_lowercase);
                own.is_some() && own == model
            });
            same.find(|r| boxes.contains(r.form.to_string().as_str()))
        });
        let Some(like) = like.cloned() else {
            let name = row.editor_id.unwrap_or_else(|| base.to_string());
            notes.push(format!(
                "{name}: a script makes it, and no container on a map looks like it"
            ));
            continue;
        };
        let kind = like.kind;
        chests.push(MadeChest {
            reference: made_reference(kind, base, row.kind, row.editor_id),
            like,
        });
    }
    Ok((chests, notes))
}

/// Adds the hidden presence copies of the named actors (spec 7.6): of a
/// base's packages, and in a whole-world layer of the references scripts
/// move ([`CopyBook`]).
fn add_presence_copies(
    inputs: &Inputs,
    mir: &Mir,
    plan: &mut Plan,
    sets: &mut BTreeMap<String, usize>,
    critter_art: &mut Vec<map_builder::CritterArt>,
    world: Option<&str>,
) -> Result<Vec<String>, ConvertError> {
    let mut notes = Vec::new();
    let records = match mir.records() {
        Ok(records) => records,
        Err(e) => {
            notes.push(format!("no records in the MIR, so no copies ({e})"));
            return Ok(notes);
        }
    };
    let index = crate::critters::read_index(inputs)?;
    let named: BTreeSet<&str> = index
        .iter()
        .filter(|e| e.name.as_ref().is_some_and(|n| !n.trim().is_empty()))
        .map(|e| e.actor.as_str())
        .collect();
    // Who may be shown later, for the actors written hidden
    // ([`copies_allowed`]).
    let reasons: BTreeMap<String, BTreeSet<mir::RefReason>> = records
        .referenced_ref_reasons()
        .map_err(stage)?
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let copied =
        |c: &map_builder::CritterPlacement| copies_allowed(c.hidden, reasons.get(&c.reference));
    let Standings {
        ref_at,
        cell_at,
        ref_by_edid,
    } = Standings::read(plan);
    let centre = |m: usize| {
        let w = &plan.maps[m].window;
        [w.x_west + w.size / 2.0, w.y_north - w.size / 2.0]
    };
    // The actors each map already places (by base).
    let base_of = |m: usize, reference: &str| -> Option<String> {
        plan.maps[m]
            .references
            .iter()
            .find(|r| r.form.to_string() == reference)
            .map(|r| r.base.to_string())
    };
    let mut present: Vec<BTreeSet<String>> = plan
        .maps
        .iter()
        .enumerate()
        .map(|(m, map)| {
            map.critters
                .iter()
                .filter(|c| copied(c) && !c.dead)
                .filter_map(|c| base_of(m, &c.reference))
                .collect()
        })
        .collect();
    let mut book = CopyBook::default();
    // Whole-world layers: scripts also relocate named actors across maps via
    // `<ActorRef>.MoveTo <MarkerRef>` or `<ActorRef>.AddScriptPackage <Pkg>`.
    // Each names one reference, and that reference gets the copy
    // ([`CopyBook`]).
    let mut script_moves: Vec<ScriptCopy> = Vec::new();
    if world.is_some() {
        // Named placed critters indexed by placed reference editor id (and
        // base editor id when unique).
        let mut actor_by_edid: BTreeMap<String, (usize, String, map_builder::CritterPlacement)> =
            BTreeMap::new();
        let mut base_edid_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut base_edid_entry: BTreeMap<String, (usize, String, map_builder::CritterPlacement)> =
            BTreeMap::new();
        for (m, map) in plan.maps.iter().enumerate() {
            for critter in map.critters.iter().filter(|c| copied(c)) {
                let Some(source) = map
                    .references
                    .iter()
                    .find(|r| r.form.to_string() == critter.reference)
                else {
                    continue;
                };
                let base = source.base.to_string();
                if !named.contains(base.as_str()) {
                    continue;
                }
                if let Some(edid) = source.editor_id.as_deref() {
                    actor_by_edid
                        .entry(edid.to_ascii_lowercase())
                        .or_insert_with(|| (m, base.clone(), critter.clone()));
                }
                if let Some(bedid) = source.base_editor_id.as_deref() {
                    let key = bedid.to_ascii_lowercase();
                    *base_edid_counts.entry(key.clone()).or_default() += 1;
                    base_edid_entry
                        .entry(key)
                        .or_insert_with(|| (m, base, critter.clone()));
                }
            }
        }
        for (key, entry) in base_edid_entry {
            if base_edid_counts.get(&key) == Some(&1) {
                actor_by_edid.entry(key).or_insert(entry);
            }
        }
        let mut pkg_by_edid: BTreeMap<String, mir::PackageRow> = BTreeMap::new();
        if let Ok(all_pkgs) = records.packages() {
            for row in all_pkgs {
                if let Some(edid) = row.editor_id.as_deref() {
                    pkg_by_edid.entry(edid.to_ascii_lowercase()).or_insert(row);
                }
            }
        }
        let own = crate::own_packages::OwnPackages::read(&records).map_err(stage)?;
        let mut all_sources: Vec<String> = Vec::new();
        if let Ok(scripts) = records.scripts() {
            for s in scripts {
                if let Some(src) = s.source {
                    all_sources.push(own.written_out(&s.form, "", src));
                }
            }
        }
        if let Ok(embedded) = records.embedded_scripts() {
            for (owner, context, src) in embedded {
                all_sources.push(own.written_out(&owner, &context, src));
            }
        }
        // Who does not stay where it is placed: whatever a script moves, by
        // name, wherever to.
        let moved = moved_by_name(&all_sources);
        // The map of a package's target, when that stays there (contracts
        // 14.145).
        let target_at = |row: &mir::PackageRow| -> Result<Option<(usize, Place)>, ConvertError> {
            let Some(form) = target_alone(row) else {
                return Ok(None);
            };
            let Some(standing) = ref_at.get(&form.to_string()) else {
                return Ok(None);
            };
            let (map, place) = Place::of(standing);
            let Some(target) = plan.maps[map]
                .cells
                .iter()
                .flat_map(|c| &c.references)
                .find(|r| r.form == *form)
            else {
                return Ok(None);
            };
            let named = |name: &Option<String>| {
                name.as_deref()
                    .is_some_and(|n| moved.contains(&n.to_ascii_lowercase()))
            };
            if named(&target.editor_id) || named(&target.base_editor_id) {
                return Ok(None);
            }
            for key in records.actor_packages(&target.base).map_err(stage)? {
                let Some(own) = records.package(&key).map_err(stage)? else {
                    continue;
                };
                let away = [&own.location, &own.location2]
                    .into_iter()
                    .flatten()
                    .filter_map(|loc| {
                        let form = match loc.location_type {
                            6 => target.linked_ref.as_ref()?.to_string(),
                            _ => loc.form.as_ref()?.to_string(),
                        };
                        match loc.location_type {
                            0 | 6 => ref_at.get(&form).map(|at| at.0.0),
                            1 => cell_at.get(&form).copied(),
                            _ => None,
                        }
                    })
                    .any(|at| at != map);
                if away {
                    return Ok(None);
                }
            }
            Ok(Some((map, place)))
        };
        for src in &all_sources {
            for (actor_key, mv) in script_actor_moves(src) {
                let Some((m, base, critter)) = actor_by_edid.get(&actor_key) else {
                    continue;
                };
                let targets: Vec<(usize, Place)> = match mv {
                    ScriptMove::MoveTo(tkey) => {
                        ref_by_edid.get(&tkey).map(Place::of).into_iter().collect()
                    }
                    ScriptMove::AddPackage(pkey)
                        if pkg_by_edid
                            .get(&pkey)
                            .is_some_and(|row| target_alone(row).is_some()) =>
                    {
                        target_at(&pkg_by_edid[&pkey])?.into_iter().collect()
                    }
                    ScriptMove::AddPackage(pkey) => pkg_by_edid
                        .get(&pkey)
                        .map(|row| {
                            [&row.location, &row.location2]
                                .into_iter()
                                .flatten()
                                .filter_map(|loc| {
                                    let form = loc.form.as_ref()?.to_string();
                                    match loc.location_type {
                                        0 => ref_at.get(&form).map(Place::of),
                                        1 => {
                                            let stays_here = plan.maps[*m]
                                                .cells
                                                .iter()
                                                .any(|c| c.form.to_string() == form);
                                            if stays_here {
                                                Some((
                                                    *m,
                                                    Place::on_map(critter.position, critter.z),
                                                ))
                                            } else {
                                                cell_at.get(&form).map(|dest| {
                                                    (*dest, Place::on_map(centre(*dest), None))
                                                })
                                            }
                                        }
                                        _ => None,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                };
                for (dest, place) in targets {
                    if dest != *m {
                        book.names(base, &critter.reference);
                        script_moves.push(ScriptCopy {
                            critter: critter.clone(),
                            dest,
                            place,
                        });
                    }
                }
            }
        }
    }
    let mut packages: BTreeMap<String, Option<mir::PackageRow>> = BTreeMap::new();
    let ways = PatrolWays::read(plan, &records);
    let mut additions = Copies::default();
    // What the packages of the named actors came to, for the report:
    // actors, locations by stored type, and what became of those on a
    // reference or a cell.
    let mut actors = 0usize;
    let mut kinds: BTreeMap<i32, usize> = BTreeMap::new();
    let (mut elsewhere, mut here, mut unknown) = (0usize, 0usize, 0usize);
    for m in 0..plan.maps.len() {
        // A body (contracts 14.88) follows no package.
        for critter in plan.maps[m]
            .critters
            .iter()
            .filter(|c| copied(c) && !c.dead)
        {
            let Some(base) = base_of(m, &critter.reference) else {
                continue;
            };
            if !named.contains(base.as_str()) {
                continue;
            }
            actors += 1;
            let Some(source) = plan.maps[m]
                .references
                .iter()
                .find(|r| r.form.to_string() == critter.reference)
            else {
                continue;
            };
            let actor = source.base.clone();
            let linked = source.linked_ref.as_ref().map(ToString::to_string);
            let keys = records.actor_packages(&actor).map_err(stage)?;
            for key in keys {
                let row = match packages.get(&key.to_string()) {
                    Some(row) => row.clone(),
                    None => {
                        let row = records.package(&key).map_err(stage)?;
                        packages.insert(key.to_string(), row.clone());
                        row
                    }
                };
                let Some(row) = row else { continue };
                for location in [&row.location, &row.location2].into_iter().flatten() {
                    *kinds.entry(location.location_type).or_default() += 1;
                    // A reference (type 0), a cell (1), or the actor's own
                    // linked reference (6).
                    let form = match location.location_type {
                        6 => linked.clone(),
                        _ => location.form.as_ref().map(ToString::to_string),
                    };
                    let Some(form) = form else {
                        unknown += 1;
                        continue;
                    };
                    let target = match location.location_type {
                        0 | 6 => ref_at.get(&form).map(Place::of),
                        1 => {
                            let stays_here = plan.maps[m]
                                .cells
                                .iter()
                                .any(|c| c.form.to_string() == form);
                            if stays_here {
                                Some((m, Place::on_map(critter.position, critter.z)))
                            } else {
                                cell_at
                                    .get(&form)
                                    .map(|dest| (*dest, Place::on_map(centre(*dest), None)))
                            }
                        }
                        _ => None,
                    };
                    let Some((dest, place)) = target else {
                        unknown += 1;
                        continue;
                    };
                    if dest == m {
                        here += 1;
                        continue;
                    }
                    elsewhere += 1;
                    if present[dest].contains(&base) {
                        continue;
                    }
                    if book.for_package(&base, &critter.reference, dest) {
                        let copy = copy_of(critter, &plan.maps[dest].stem, place);
                        additions.add(dest, copy, place.inside);
                    } else {
                        additions.move_in(&critter.reference, dest, place);
                    }
                }
                for (dest, place) in ways.places(&row, source.linked_ref.as_ref(), &ref_at) {
                    if dest == m || present[dest].contains(&base) {
                        continue;
                    }
                    if book.for_package(&base, &critter.reference, dest) {
                        let copy = copy_of(critter, &plan.maps[dest].stem, place);
                        additions.add(dest, copy, place.inside);
                    } else {
                        additions.move_in(&critter.reference, dest, place);
                    }
                }
            }
            present[m].insert(base);
        }
    }
    // Actors whose own cell no map builds: the MIR's other cells.
    let away = cells_without(mir, |form| cell_at.contains_key(form))?;
    let placed_anywhere: BTreeSet<String> = present.iter().flatten().cloned().collect();
    let (mut homeless, mut homeless_actors) = (0usize, 0usize);
    for cell in &away {
        for reference in &cell.references {
            let base = reference.base.to_string();
            if reference.base_kind.as_deref() != Some("NPC_")
                || reference.flags.deleted
                || !reference.flags.persistent
                || !named.contains(base.as_str())
                || placed_anywhere.contains(&base)
            {
                continue;
            }
            let linked = reference.linked_ref.as_ref().map(ToString::to_string);
            let mut dests: BTreeMap<usize, Place> = BTreeMap::new();
            for key in records.actor_packages(&reference.base).map_err(stage)? {
                let row = match packages.get(&key.to_string()) {
                    Some(row) => row.clone(),
                    None => {
                        let row = records.package(&key).map_err(stage)?;
                        packages.insert(key.to_string(), row.clone());
                        row
                    }
                };
                let Some(row) = row else { continue };
                for location in [&row.location, &row.location2].into_iter().flatten() {
                    let form = match location.location_type {
                        6 => linked.clone(),
                        _ => location.form.as_ref().map(ToString::to_string),
                    };
                    let target = form.and_then(|form| match location.location_type {
                        0 | 6 => ref_at.get(&form).map(Place::of),
                        1 => cell_at
                            .get(&form)
                            .map(|dest| (*dest, Place::on_map(centre(*dest), None))),
                        _ => None,
                    });
                    if let Some((dest, place)) = target {
                        let first = dests.entry(dest).or_insert(place);
                        if place.inside && !first.inside {
                            *first = place;
                        }
                    }
                }
                for (dest, place) in ways.places(&row, reference.linked_ref.as_ref(), &ref_at) {
                    let first = dests.entry(dest).or_insert(place);
                    if place.inside && !first.inside {
                        *first = place;
                    }
                }
            }
            let mut copied = false;
            for (dest, place) in dests {
                if !book.for_package(&base, &reference.form.to_string(), dest) {
                    continue;
                }
                let (people, _) = map::critter_inputs_into(
                    &plan.maps[dest].inputs,
                    std::slice::from_ref(cell),
                    std::slice::from_ref(reference),
                    sets,
                    critter_art,
                    None,
                    Some(&records),
                )?;
                let Some(mut copy) = people.into_iter().find(|c| !c.dead) else {
                    book.by_reference
                        .remove(&(reference.form.to_string(), dest));
                    continue;
                };
                copy.reference = format!("{}@{}", reference.form, plan.maps[dest].stem);
                copy.position = place.at;
                copy.z = place.z;
                copy.hidden = true;
                copy.presence_of = Some(reference.form.to_string());
                additions.add(dest, copy, place.inside);
                homeless += 1;
                copied = true;
            }
            homeless_actors += usize::from(copied);
        }
    }
    let (fetched, missed, called) = match world {
        Some(text) => {
            let rooms = crate::world::rooms_not_built(text);
            fetched_people(plan, &records, &away, &ref_at, &rooms)?
        }
        None => Default::default(),
    };
    let (mut fetched_copies, mut bare) = (0usize, 0usize);
    for (cell, reference, dests) in &fetched {
        for (dest, (place, texts)) in dests {
            let waits = format!(
                "{} ({}) of {} waits hidden on map {}, brought by {}",
                reference.form,
                reference.editor_id.as_deref().unwrap_or("no name"),
                cell.editor_id.as_deref().unwrap_or("a cell with no name"),
                plan.maps[*dest].stem,
                first_of(texts),
            );
            if !book.for_script(&reference.form.to_string(), *dest) {
                // A package brought them there already, if they have a figure.
                additions.move_in(&reference.form.to_string(), *dest, *place);
                notes.push(format!("{waits}; a package leads there too"));
                continue;
            }
            let (people, _) = map::critter_inputs_into(
                &plan.maps[*dest].inputs,
                std::slice::from_ref(cell),
                std::slice::from_ref(reference),
                sets,
                critter_art,
                None,
                Some(&records),
            )?;
            // Nobody without a figure, and nobody the data has dead.
            let Some(person) = people.into_iter().find(|c| !c.dead) else {
                notes.push(format!("{} has no figure, so no copy", reference.form));
                bare += 1;
                continue;
            };
            let copy = copy_of(&person, &plan.maps[*dest].stem, *place);
            additions.add(*dest, copy, place.inside);
            notes.push(waits);
            fetched_copies += 1;
        }
    }
    // The script-driven copies, of the reference each script names.
    let mut script_copies = 0usize;
    for mv in script_moves {
        // Not where it stands itself (a map two districts share it with).
        let stands = plan.maps[mv.dest]
            .critters
            .iter()
            .any(|c| c.reference == mv.critter.reference);
        if stands {
            continue;
        }
        if book.for_script(&mv.critter.reference, mv.dest) {
            let copy = copy_of(&mv.critter, &plan.maps[mv.dest].stem, mv.place);
            additions.add(mv.dest, copy, mv.place.inside);
            script_copies += 1;
        } else {
            additions.move_in(&mv.critter.reference, mv.dest, mv.place);
        }
    }
    let count = additions.list.len();
    for (dest, copy) in additions.list {
        notes.push(format!(
            "{} ({}) on map {}",
            copy.reference, copy.name, plan.maps[dest].stem
        ));
        plan.maps[dest].critters.push(copy);
    }
    let kinds: Vec<String> = kinds
        .iter()
        .map(|(kind, n)| format!("type {kind} x{n}"))
        .collect();
    notes.push(format!(
        "{count} copies ({script_copies} from script MoveTo/AddScriptPackage); {actors} named actors placed, {} packages read; locations with a form: \
         {} ({} on a map of the layer, {here} of them on the actor's own map, {elsewhere} on \
         another; {unknown} not on any map of the layer)",
        packages.len(),
        if kinds.is_empty() {
            "none".to_owned()
        } else {
            kinds.join(", ")
        },
        here + elsewhere,
    ));
    notes.push(format!(
        "{homeless} of them for {homeless_actors} named actors whose own cell no map builds \
         ({} such cells in the MIR)",
        away.len()
    ));
    if world.is_some() {
        notes.push(format!(
            "{fetched_copies} of them for {} people no map holds, whom a script's MoveTo fetches; \
             {called} more are only called to the player or to a place a variable holds, and \
             get none; {missed} the extract did not read, {bare} copies left out for want of a \
             figure",
            fetched.len()
        ));
        if missed + bare > 0 {
            eprintln!(
                "warning: scripts fetch people no map holds who will be missing in the game: \
                 {missed} the extract did not read, {bare} copies without a figure"
            );
        }
    }
    Ok(notes)
}

/// Contracts 14.127: whoever follows somebody has a hidden copy on each map of
/// that one's where the records let the follow hold while the one followed is
/// there ([`crate::followers`]). Run after [`add_presence_copies`], whose
/// copies are places of the ones followed. The copy stands beside the one
/// followed. Returns the notes for the report, the undecided places included.
fn add_follower_copies(mir: &Mir, plan: &mut Plan) -> Result<Vec<String>, ConvertError> {
    // Without records nobody follows; the presence copies have said so.
    let Ok(records) = mir.records() else {
        return Ok(Vec::new());
    };
    let cast = Cast::read(plan, &records)?;
    let people = cast.people(&records)?;
    let answers = crate::followers::along(&people, &cast.quests.facts);
    let mut notes = Vec::new();
    let mut waiting: Vec<&crate::followers::Answer> = Vec::new();
    let (mut never, mut visits) = (0usize, 0usize);
    for answer in &answers {
        match answer.verdict {
            crate::followers::Verdict::Along => waiting.push(answer),
            crate::followers::Verdict::Open => notes.push(format!(
                "open: {} with {} on map {}: {}",
                cast.name(plan, &answer.who),
                cast.name(plan, &answer.leader),
                plan.maps[answer.map].stem,
                answer.because
            )),
            crate::followers::Verdict::Never => never += 1,
            crate::followers::Verdict::Visit => visits += 1,
        }
    }
    let on = |plan: &Plan, who: &str, map: usize| {
        plan.maps[map]
            .critters
            .iter()
            .find(|c| person_of(c) == who)
            .cloned()
    };
    // One who follows a follower waits for that one's copy.
    let mut added = 0usize;
    loop {
        let before = waiting.len();
        let mut left = Vec::new();
        for answer in waiting {
            let Some(beside) = on(plan, &answer.leader, answer.map) else {
                left.push(answer);
                continue;
            };
            let Some(&(home, i)) = cast.at.get(&answer.who) else {
                continue;
            };
            let mut copy = plan.maps[home].critters[i].clone();
            copy.reference = format!("{}@{}", answer.who, plan.maps[answer.map].stem);
            copy.position = beside.position;
            copy.z = beside.z;
            copy.hidden = true;
            copy.presence_of = Some(answer.who.clone());
            copy.with = Some(beside.reference.clone());
            notes.push(format!(
                "{} ({}) on map {} with {}: {}",
                copy.reference,
                copy.name,
                plan.maps[answer.map].stem,
                cast.name(plan, &answer.leader),
                answer.because
            ));
            plan.maps[answer.map].critters.push(copy);
            added += 1;
        }
        waiting = left;
        if waiting.is_empty() || waiting.len() == before {
            break;
        }
    }
    notes.push(format!(
        "{added} copies of those who follow somebody; at {never} places the two are never together, \
         {visits} are visits at set hours"
    ));
    Ok(notes)
}

/// The placed reference a critter is, or is a copy of.
fn person_of(critter: &map_builder::CritterPlacement) -> &str {
    critter.presence_of.as_ref().unwrap_or(&critter.reference)
}

/// What the scripts do with quests ([`crate::followers::Facts`]).
struct Quests {
    facts: crate::followers::Facts,
    /// Every script text with its owner and where in the owner it is.
    sources: Vec<(mir::FormKey, String, String)>,
}

impl Quests {
    fn read(records: &mir::Records) -> Result<Self, ConvertError> {
        let mut sources = records.embedded_scripts().map_err(stage)?;
        for script in records.scripts().map_err(stage)? {
            if let Some(source) = script.source {
                sources.push((script.form, String::new(), source));
            }
        }
        let own = crate::own_packages::OwnPackages::read(records).map_err(stage)?;
        for (owner, context, source) in &mut sources {
            *source = own.written_out(owner, context, std::mem::take(source));
        }
        let quests = records.quest_variables().map_err(stage)?;
        let staged: BTreeMap<String, String> = quests
            .iter()
            .filter(|q| q.has_stages)
            .filter_map(|q| {
                Some((
                    q.editor_id.as_ref()?.to_ascii_lowercase(),
                    q.form.to_string(),
                ))
            })
            .collect();
        let with_stages: BTreeSet<&String> = staged.values().collect();
        // The values each variable is set to, by its name; none when one of
        // them is no plain number. Who sets a quest's stage, and to which.
        let mut set: BTreeMap<String, Option<Vec<f64>>> = BTreeMap::new();
        /// The stage set, and the quest and stage that set it.
        type Site = (u32, Option<(String, u32)>);
        let mut begins: BTreeMap<String, Vec<Site>> = BTreeMap::new();
        for (owner, context, source) in &sources {
            for line in source.lines().map(|l| l.split(';').next().unwrap_or("")) {
                if let Some((name, value)) = variable_set(line) {
                    let values = set.entry(name).or_insert_with(|| Some(vec![0.0]));
                    match (value.parse::<f64>(), values.as_mut()) {
                        (Ok(n), Some(list)) => list.push(n),
                        _ => *values = None,
                    }
                }
                let Some((quest, to)) = stage_set(line) else {
                    continue;
                };
                if let Some(quest) = staged.get(&quest) {
                    let owner = owner.to_string();
                    let by = stage_of(context)
                        .filter(|_| with_stages.contains(&owner))
                        .map(|stage| (owner, stage));
                    begins.entry(quest.clone()).or_default().push((to, by));
                }
            }
        }
        let mut facts = crate::followers::Facts::default();
        for (quest, sites) in begins {
            let Some(lowest) = sites.iter().map(|s| s.0).min() else {
                continue;
            };
            let first: Option<Vec<(String, u32)>> = sites
                .into_iter()
                .filter(|s| s.0 == lowest)
                .map(|s| s.1)
                .collect();
            if let Some((by, stage)) = first.and_then(|f| {
                f.into_iter().reduce(|a, b| {
                    // Two different quests decide nothing: the empty name.
                    if a.0 == b.0 {
                        (a.0, a.1.min(b.1))
                    } else {
                        (String::new(), 0)
                    }
                })
            }) && !by.is_empty()
                && by != quest
            {
                facts.begun_by.insert(quest, (by, stage));
            }
        }
        for quest in quests {
            for (index, name) in quest.variables {
                let values = match set.get(&name.to_ascii_lowercase()) {
                    Some(None) => continue,
                    Some(Some(list)) => list.clone(),
                    None => vec![0.0],
                };
                facts.values.insert((quest.form.to_string(), index), values);
            }
        }
        Ok(Self { facts, sources })
    }
}

/// The stage of a quest a script belongs to, from its context.
fn stage_of(context: &str) -> Option<u32> {
    let mut words = context.split_ascii_whitespace();
    (words.next() == Some("stage")).then(|| words.next()?.parse().ok())?
}

/// `set [owner.]name to value` of a script line: the name, lowercase, and the
/// value.
fn variable_set(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    let (word, rest) = line.split_once(|c: char| c.is_ascii_whitespace())?;
    if !word.eq_ignore_ascii_case("set") {
        return None;
    }
    let at = rest.to_ascii_lowercase().find(" to ")?;
    let name = rest[..at].rsplit('.').next()?.trim().trim_matches('"');
    Some((name.to_ascii_lowercase(), rest[at + 4..].trim()))
}

/// `SetStage quest n` or `StartQuest quest` of a script line: the quest's
/// editor id, lowercase, and the stage.
fn stage_set(line: &str) -> Option<(String, u32)> {
    let mut words = line
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|w| !w.is_empty());
    let verb = words.next()?;
    let quest = words.next()?.to_ascii_lowercase();
    if verb.eq_ignore_ascii_case("startquest") {
        return Some((quest, 0));
    }
    let stage = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    verb.eq_ignore_ascii_case("setstage")
        .then_some((quest, stage))
}

/// Everybody on the maps, for [`add_follower_copies`].
struct Cast {
    /// Each living person's own critter, or the first of the copies: the map
    /// and the place in its list.
    at: BTreeMap<String, (usize, usize)>,
    /// The map each was placed on, for those who have one.
    home: BTreeMap<String, usize>,
    /// The maps each has an object on.
    maps: BTreeMap<String, BTreeSet<usize>>,
    /// Each person's record and linked reference.
    rows: BTreeMap<String, (mir::FormKey, Option<mir::FormKey>)>,
    /// The person of each editor id, lowercase.
    by_edid: BTreeMap<String, String>,
    standings: Standings,
    /// The maps of each cell and each worldspace.
    ground: BTreeMap<String, BTreeSet<usize>>,
    ways: PatrolWays,
    quests: Quests,
    first_plugin: String,
}

impl Cast {
    fn read(plan: &Plan, records: &mir::Records) -> Result<Self, ConvertError> {
        let mut at: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let mut home = BTreeMap::new();
        let mut maps: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        let mut ground: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        for (m, map) in plan.maps.iter().enumerate() {
            for cell in &map.cells {
                ground.entry(cell.form.to_string()).or_default().insert(m);
                if let mir::CellLocation::Exterior {
                    worldspace_form, ..
                } = &cell.location
                {
                    let world = worldspace_form.to_string();
                    ground.entry(world).or_default().insert(m);
                }
            }
            let w = &map.window;
            let indoors = map.cells.iter().all(|c| c.is_interior());
            for (i, critter) in map.critters.iter().enumerate().filter(|(_, c)| !c.dead) {
                // The builder leaves out a copy beyond the map.
                if critter.presence_of.is_some()
                    && !indoors
                    && !in_window([w.x_west, w.y_north], w.size, critter.position)
                {
                    continue;
                }
                let who = person_of(critter).to_owned();
                maps.entry(who.clone()).or_default().insert(m);
                if critter.presence_of.is_none() && !home.contains_key(&who) {
                    home.insert(who.clone(), m);
                    at.insert(who, (m, i));
                } else {
                    at.entry(who).or_insert((m, i));
                }
            }
        }
        let ways = PatrolWays::read(plan, records);
        let mut rows = BTreeMap::new();
        let mut by_edid = BTreeMap::new();
        for person in records.placed_people().map_err(stage)? {
            let who = person.form.to_string();
            if !at.contains_key(&who) {
                continue;
            }
            if let Some(edid) = person.editor_id {
                by_edid.insert(edid.to_ascii_lowercase(), who.clone());
            }
            if let Some(base) = person.base {
                let linked = ways.links.get(&who).cloned();
                rows.insert(who, (base, linked));
            }
        }
        let plugins = records.plugin_masters().map_err(stage)?;
        Ok(Self {
            at,
            home,
            maps,
            rows,
            standings: Standings::read(plan),
            ground,
            ways,
            by_edid,
            quests: Quests::read(records)?,
            first_plugin: plugins.into_iter().next().map_or_else(String::new, |p| p.0),
        })
    }

    /// Somebody's name and reference, for the report.
    fn name(&self, plan: &Plan, who: &str) -> String {
        self.at.get(who).map_or_else(
            || who.to_owned(),
            |&(m, i)| format!("{} ({who})", plan.maps[m].critters[i].name),
        )
    }

    /// Everybody with a package, as [`crate::followers`] asks for them.
    fn people(
        &self,
        records: &mir::Records,
    ) -> Result<Vec<crate::followers::Person>, ConvertError> {
        let mut rows: BTreeMap<String, Option<mir::PackageRow>> = BTreeMap::new();
        let mut people = Vec::new();
        for (who, (base, _)) in &self.rows {
            let mut packages = Vec::new();
            for key in records.actor_packages(base).map_err(stage)? {
                let row = match rows.get(&key.to_string()) {
                    Some(row) => row,
                    None => {
                        let row = records.package(&key).map_err(stage)?;
                        rows.entry(key.to_string()).or_insert(row)
                    }
                };
                if let Some(row) = row {
                    packages.push(self.package(row, who));
                }
            }
            people.push(crate::followers::Person {
                reference: who.clone(),
                home: self.home.get(who).copied(),
                maps: self.maps.get(who).cloned().unwrap_or_default(),
                packages,
                moves: Vec::new(),
            });
        }
        self.moves(records, &mut people)?;
        Ok(people)
    }

    /// The scripts' moves of everybody.
    fn moves(
        &self,
        records: &mir::Records,
        people: &mut [crate::followers::Person],
    ) -> Result<(), ConvertError> {
        let index: BTreeMap<String, usize> = people
            .iter()
            .enumerate()
            .map(|(i, p)| (p.reference.clone(), i))
            .collect();
        let packages: BTreeMap<String, mir::PackageRow> = records
            .packages()
            .map_err(stage)?
            .into_iter()
            .filter_map(|row| Some((row.editor_id.as_ref()?.to_ascii_lowercase(), row)))
            .collect();
        for (owner, context, source) in &self.quests.sources {
            for (actor, what) in script_actor_moves(source) {
                let Some(&i) = self.by_edid.get(&actor).and_then(|who| index.get(who)) else {
                    continue;
                };
                let who = people[i].reference.clone();
                let (to, package) = match what {
                    ScriptMove::MoveTo(target) => {
                        let Some(standing) = self.standings.ref_by_edid.get(&target) else {
                            continue;
                        };
                        (BTreeSet::from([standing.0.0]), None)
                    }
                    ScriptMove::AddPackage(name) => {
                        let Some(row) = packages.get(&name) else {
                            continue;
                        };
                        let package = self.package(row, &who);
                        let crate::followers::Leads::To(to) = package.leads.clone() else {
                            continue;
                        };
                        (to, Some(package))
                    }
                };
                people[i].moves.push(crate::followers::Move {
                    name: format!("{owner} {context}").trim_end().to_owned(),
                    to,
                    when: self.known_at(records, owner, context)?,
                    package,
                });
            }
        }
        Ok(())
    }

    /// What is known to hold once a script has run, and stays so: the stage
    /// it belongs to, or the stages its line of dialogue asks for.
    fn known_at(
        &self,
        records: &mir::Records,
        owner: &mir::FormKey,
        context: &str,
    ) -> Result<Option<Vec<crate::followers::Clause>>, ConvertError> {
        use crate::followers::{Condition, Literal, Op, Var};
        if let Some(stage) = stage_of(context) {
            let reached = Literal::Compare(Var::Stage(owner.to_string()), Op::Ge, f64::from(stage));
            return Ok(Some(vec![vec![vec![reached]]]));
        }
        if !context.starts_with("result") {
            return Ok(None);
        }
        let rows = records.conditions(owner).map_err(stage)?;
        let lasting = |c: Condition| match c {
            Condition::Is(Literal::Compare(v @ Var::Stage(_), Op::Eq | Op::Ge, n)) => {
                Some(vec![Literal::Compare(v, Op::Ge, n)])
            }
            Condition::Is(
                l @ Literal::Compare(Var::Stage(_), Op::Gt, _)
                | l @ Literal::Compare(Var::Done(..), Op::Eq | Op::Ge | Op::Gt, _),
            ) => Some(vec![l]),
            _ => None,
        };
        Ok(Some(
            self.conditions(&rows, owner, "")
                .into_iter()
                .filter_map(|group| group.into_iter().map(lasting).collect())
                .collect(),
        ))
    }

    /// A package of `who`'s.
    fn package(&self, row: &mir::PackageRow, who: &str) -> crate::followers::Package {
        use crate::followers::Leads;
        let target = row
            .target
            .as_ref()
            .and_then(|t| t.form.as_ref())
            .map(ToString::to_string);
        let kind = row.type_name.as_deref().unwrap_or("");
        let follow = matches!(kind, "follow" | "accompany");
        let whom = target.as_ref().filter(|_| follow).and_then(|t| {
            if self.at.contains_key(t) {
                return Some(t.clone());
            }
            // A record that only one person on the maps has.
            let mut of = self.rows.iter().filter(|(_, r)| r.0.to_string() == *t);
            of.next()
                .filter(|_| of.next().is_none())
                .map(|r| r.0.clone())
        });
        let mut to: BTreeSet<usize> = BTreeSet::new();
        let mut beside = None;
        for location in [&row.location, &row.location2].into_iter().flatten() {
            let form = location.form.as_ref().map(ToString::to_string);
            match (location.location_type, form) {
                (0, Some(form)) => match self.maps.get(&form) {
                    Some(maps) if form != who && maps.len() > 1 => beside = Some(maps.clone()),
                    _ => to.extend(self.standings.ref_at.get(&form).map(|s| s.0.0)),
                },
                (1, Some(form)) => to.extend(self.standings.cell_at.get(&form)),
                (3, _) => to.extend(self.home.get(who)),
                (6, _) => {
                    let mut at = self.rows.get(who).and_then(|r| r.1.clone());
                    let mut seen = BTreeSet::new();
                    while let Some(point) = at.map(|p| p.to_string())
                        && seen.insert(point.clone())
                    {
                        to.extend(self.standings.ref_at.get(&point).map(|s| s.0.0));
                        at = self.ways.links.get(&point).cloned();
                    }
                }
                _ => {}
            }
        }
        // A round leads to each of its posts (contracts 14.182).
        let linked = self.rows.get(who).and_then(|r| r.1.as_ref());
        let posts = self.ways.posts(row, linked, &self.standings.ref_at);
        to.extend(posts.iter().map(|(m, _)| *m));
        if to.is_empty()
            && !follow
            && let Some(target) = target.filter(|t| !self.at.contains_key(t))
        {
            to.extend(self.standings.ref_at.get(&target).map(|s| s.0.0));
        }
        let near_here = row.location.as_ref().is_none_or(|l| l.location_type == 2);
        let leads = match beside {
            Some(maps) if to.is_empty() => Leads::Beside(maps),
            _ if to.is_empty() && near_here => Leads::Stay,
            _ => Leads::To(to),
        };
        let hours = row.schedule.as_ref().and_then(|s| {
            let from = u32::try_from(s.hour).ok()?;
            let long = u32::try_from(s.duration)
                .ok()
                .filter(|d| (1..24).contains(d))?;
            Some((0..long).map(|h| (from + h) % 24).collect())
        });
        let days = row.schedule.as_ref().and_then(|s| match s.day_of_week {
            day @ 0..=6 => Some(BTreeSet::from([u32::try_from(day).ok()?])),
            7 => Some((1..=5).collect()),
            8 => Some(BTreeSet::from([0, 6])),
            9 => Some(BTreeSet::from([1, 3, 5])),
            10 => Some(BTreeSet::from([2, 4])),
            _ => None,
        });
        crate::followers::Package {
            name: row
                .editor_id
                .clone()
                .unwrap_or_else(|| row.form.to_string()),
            follows: whom.filter(|w| w != who),
            conditions: self.conditions(&row.conditions, &row.form, who),
            hours,
            days,
            leads,
        }
    }

    /// The conditions of a record that `who` has, in their groups.
    fn conditions(
        &self,
        rows: &[mir::ConditionRow],
        owner: &mir::FormKey,
        who: &str,
    ) -> Vec<Vec<crate::followers::Condition>> {
        let mut out = Vec::new();
        let mut group = Vec::new();
        for row in rows {
            if let Some(condition) = self.condition(row, owner, who) {
                group.push(condition);
            }
            if !row.is_or {
                out.push(std::mem::take(&mut group));
            }
        }
        out.push(group);
        out.retain(|g| !g.is_empty());
        out
    }

    fn condition(
        &self,
        row: &mir::ConditionRow,
        owner: &mir::FormKey,
        who: &str,
    ) -> Option<crate::followers::Condition> {
        use crate::followers::{Condition, Literal, Op, Var};
        // The functions, by their numbers in the records.
        const TIME: u32 = 18;
        const DISABLED: u32 = 35;
        const DEAD: u32 = 46;
        const RUNNING: u32 = 56;
        const STAGE: u32 = 58;
        const STAGE_DONE: u32 = 59;
        const IN_CELL: u32 = 67;
        const IN_FACTION: u32 = 71;
        const VARIABLE: u32 = 79;
        const IN_WORLDSPACE: u32 = 310;
        const COMPLETED: u32 = 546;
        let op = Op::parse(&row.comparison)?;
        let about = row
            .param1_ref
            .clone()
            .or_else(|| mir::param_form(row.param1, owner, &self.first_plugin))
            .map_or_else(|| row.param1.to_string(), |k| k.to_string());
        let on = row
            .reference
            .as_ref()
            .map_or_else(|| who.to_owned(), ToString::to_string);
        let other = |text: String| Some(Var::Other(text));
        let flag = |text: String| Var::Flag(text);
        let named = format!("{} {on} {about} {}", row.function, row.param2);
        let (var, value) = match (row.value, &row.global) {
            (Some(value), None) => (None, value),
            // Compared with a number the game keeps: anything.
            (_, global) => (other(format!("{named} {global:?}")), 0.0),
        };
        if var.is_none()
            && !matches!(row.run_on, 1 | 3 | 4)
            && matches!(row.function, IN_CELL | IN_WORLDSPACE)
        {
            let maps = self.ground.get(&about).cloned().unwrap_or_default();
            let else_ = Literal::Compare(flag(named), op, value);
            return Some(Condition::On {
                who: on,
                maps,
                holds: [op.holds(0.0, value), op.holds(1.0, value)],
                else_,
            });
        }
        let var = var.unwrap_or_else(|| match (row.run_on, row.function) {
            (1 | 3 | 4, _) => Var::Other(format!("{} {named}", row.run_on)),
            (_, STAGE) => Var::Stage(about),
            (_, STAGE_DONE) => Var::Done(about, row.param2),
            (_, VARIABLE) => Var::Quest(about, row.param2),
            (_, RUNNING | COMPLETED) => Var::Runs(about, row.function),
            (_, TIME) => Var::Hour,
            (_, DEAD | DISABLED | IN_FACTION) => flag(named),
            _ => Var::Other(named),
        });
        Some(Condition::Is(Literal::Compare(var, op, value)))
    }
}

/// The editor ids (lowercase) a script's `player.MoveTo` names, from every
/// script, quest stage and dialogue result of the records.
fn player_destinations(mir: &mir::Mir) -> Result<BTreeSet<String>, ConvertError> {
    let records = mir.records().map_err(stage)?;
    let mut out = BTreeSet::new();
    for script in records.scripts().map_err(stage)? {
        out.extend(player_move_targets(script.source.as_deref().unwrap_or("")));
    }
    for (_, _, source) in records.embedded_scripts().map_err(stage)? {
        out.extend(player_move_targets(&source));
    }
    Ok(out)
}

/// One staying-place claim of a placed living person at optional scheduled hours.
type PeoplePlaces = BTreeMap<String, Vec<(i32, Option<u32>)>>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct StayClaim {
    person: String,
    /// Bitmask of hours `0..24` when schedule specifies `0 <= hour < 24`; `None` for any/unknown.
    hours: Option<u32>,
}

fn schedule_hours_mask(schedule: Option<fnv_esm::PackageSchedule>) -> Option<u32> {
    let s = schedule?;
    if !(0..24).contains(&s.hour) {
        return None;
    }
    let dur = s.duration.clamp(1, 24);
    let mut mask = 0u32;
    for d in 0..dur {
        let h = (i32::from(s.hour) + d).rem_euclid(24);
        mask |= 1u32 << h;
    }
    Some(mask)
}

fn hours_meet(a: Option<u32>, b: Option<u32>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x & y) != 0,
        _ => true,
    }
}

/// Staying-place claims for markers: only seats, beds, or spots named by a
/// non-patrol, non-follower, non-flee package of a placed living person (via
/// `actor_packages` or script `AddScriptPackage`), and actor `MoveTo` targets.
/// Unreferenced furniture chairs, patrol points, linked-ref patrol chains,
/// and player arrival markers are excluded (contracts 14.136).
/// Returns `(stay_claims_by_marker, unconditional_stay_targets_by_person)`.
/// The second map records placed living actors whose `actor_packages` list
/// hits an unconditional, unscheduled staying-place package (non-dialogue)
/// before any non-dialogue current/editor-location package.
fn collect_person_stay_places(
    maps: &[MapRun],
    records: Option<&mir::Records>,
    player_destinations: &BTreeSet<String>,
) -> (
    BTreeMap<String, Vec<StayClaim>>,
    BTreeMap<String, Vec<String>>,
) {
    let mut out: BTreeMap<String, Vec<StayClaim>> = BTreeMap::new();
    let mut unconditional_targets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Some(records) = records else {
        return (out, unconditional_targets);
    };
    let mut by_base: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
    let mut actor_by_edid: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    let mut base_edid_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut base_edid_entry: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    let mut actor_refs: BTreeSet<String> = BTreeSet::new();
    let mut player_dest_refs: BTreeSet<String> = BTreeSet::new();
    let mut ref_by_edid: BTreeMap<String, String> = BTreeMap::new();

    for map in maps {
        let living_orig: BTreeSet<&str> = map
            .critters
            .iter()
            .filter(|c| !c.dead && c.presence_of.is_none())
            .map(|c| c.reference.as_str())
            .collect();
        for r in &map.references {
            if r.flags.deleted {
                continue;
            }
            let key = r.form.to_string();
            let is_actor = matches!(r.kind, mir::RefKind::Npc | mir::RefKind::Creature)
                || matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"))
                || r.form.local_id == 0x14
                || r.form.local_id == 0x07;
            if is_actor {
                actor_refs.insert(key.clone());
            }
            if let Some(eid) = r.editor_id.as_deref() {
                let low = eid.to_ascii_lowercase();
                ref_by_edid
                    .entry(low.clone())
                    .or_insert_with(|| key.clone());
                if player_destinations.contains(&low) {
                    player_dest_refs.insert(key.clone());
                }
            }
            if living_orig.contains(key.as_str()) {
                let linked = r.linked_ref.as_ref().map(ToString::to_string);
                by_base
                    .entry(r.base.to_string())
                    .or_default()
                    .push((key.clone(), linked.clone()));
                if let Some(eid) = r.editor_id.as_deref() {
                    actor_by_edid
                        .entry(eid.to_ascii_lowercase())
                        .or_insert_with(|| (key.clone(), linked.clone()));
                }
                if let Some(beid) = r.base_editor_id.as_deref() {
                    let low = beid.to_ascii_lowercase();
                    *base_edid_counts.entry(low.clone()).or_default() += 1;
                    base_edid_entry.entry(low).or_insert((key, linked));
                }
            }
        }
        for c in &map.cells {
            for r in &c.references {
                if r.flags.deleted {
                    continue;
                }
                let key = r.form.to_string();
                if let Some(eid) = r.editor_id.as_deref() {
                    let low = eid.to_ascii_lowercase();
                    ref_by_edid
                        .entry(low.clone())
                        .or_insert_with(|| key.clone());
                    if player_destinations.contains(&low) {
                        player_dest_refs.insert(key);
                    }
                }
            }
        }
    }
    for (k, entry) in base_edid_entry {
        if base_edid_counts.get(&k) == Some(&1) {
            actor_by_edid.entry(k).or_insert(entry);
        }
    }

    let push_claim = |out: &mut BTreeMap<String, Vec<StayClaim>>,
                      marker: String,
                      person: String,
                      hours: Option<u32>| {
        if actor_refs.contains(&marker) || player_dest_refs.contains(&marker) {
            return;
        }
        if let Some((_, id_hex)) = marker.rsplit_once(':')
            && matches!(u32::from_str_radix(id_hex, 16), Ok(0x14 | 0x07))
        {
            return;
        }
        let claim = StayClaim { person, hours };
        let list = out.entry(marker).or_default();
        if !list.contains(&claim) {
            list.push(claim);
        }
    };

    let package_stay_targets = |row: &mir::PackageRow, linked: Option<&str>| {
        // Leave out patrol (13), sandbox (12), and moving-target
        // follow/escort/accompany/flee packages (1, 2, 7, 10): people do not
        // stay at waypoints or wander centres there.
        if matches!(row.package_type, Some(1 | 2 | 7 | 10 | 12 | 13)) {
            return (None, Vec::new());
        }
        let hours = schedule_hours_mask(row.schedule);
        let mut targets = Vec::new();
        for loc in [&row.location, &row.location2].into_iter().flatten() {
            let f = match loc.location_type {
                0 => loc.form.as_ref().map(ToString::to_string),
                6 => linked.map(str::to_owned),
                _ => None,
            };
            if let Some(form) = f {
                targets.push(form);
            }
        }
        for tgt in [&row.target, &row.target2].into_iter().flatten() {
            if tgt.target_type == 0
                && let Some(form) = &tgt.form
            {
                targets.push(form.to_string());
            }
        }
        (hours, targets)
    };

    let mut pkg_cache: BTreeMap<String, Option<mir::PackageRow>> = BTreeMap::new();
    let mut pkg_by_edid: BTreeMap<String, mir::PackageRow> = BTreeMap::new();
    if let Ok(all_pkgs) = records.packages() {
        for row in all_pkgs {
            if let Some(edid) = row.editor_id.as_deref() {
                pkg_by_edid
                    .entry(edid.to_ascii_lowercase())
                    .or_insert_with(|| row.clone());
            }
            pkg_cache.insert(row.form.to_string(), Some(row));
        }
    }

    for (base_key, actors) in &by_base {
        let Some((plugin, local)) = base_key.split_once(':') else {
            continue;
        };
        let Ok(local_id) = u32::from_str_radix(local, 16) else {
            continue;
        };
        let base_form = mir::FormKey {
            plugin: plugin.to_owned(),
            local_id,
        };
        let Ok(pkg_keys) = records.actor_packages(&base_form) else {
            continue;
        };
        let mut saw_spawn_loc: BTreeSet<String> = BTreeSet::new();
        for pkg_key in pkg_keys {
            let pkey = pkg_key.to_string();
            let row = match pkg_cache.get(&pkey) {
                Some(r) => r.clone(),
                None => {
                    let r = records.package(&pkg_key).ok().flatten();
                    pkg_cache.insert(pkey, r.clone());
                    r
                }
            };
            let Some(row) = row else {
                continue;
            };
            let is_non_dialogue = row.package_type != Some(15);
            let keeps_spawn = is_non_dialogue
                && [&row.location, &row.location2]
                    .into_iter()
                    .flatten()
                    .any(|loc| matches!(loc.location_type, 2 | 3));
            for (person, linked) in actors {
                let (hours, targets) = package_stay_targets(&row, linked.as_deref());
                for marker in &targets {
                    push_claim(&mut out, marker.clone(), person.clone(), hours);
                }
                if keeps_spawn {
                    saw_spawn_loc.insert(person.clone());
                } else if is_non_dialogue
                    && row.conditions.is_empty()
                    && hours.is_none()
                    && !saw_spawn_loc.contains(person)
                    && !unconditional_targets.contains_key(person)
                {
                    let valid: Vec<String> = targets
                        .into_iter()
                        .filter(|m| {
                            !actor_refs.contains(m)
                                && !player_dest_refs.contains(m)
                                && !m.rsplit_once(':').is_some_and(|(_, id_hex)| {
                                    matches!(u32::from_str_radix(id_hex, 16), Ok(0x14 | 0x07))
                                })
                        })
                        .collect();
                    if !valid.is_empty() {
                        unconditional_targets.insert(person.clone(), valid);
                    }
                }
            }
        }
    }

    let own = crate::own_packages::OwnPackages::read(records).unwrap_or_default();
    let mut sources: Vec<String> = Vec::new();
    if let Ok(scripts) = records.scripts() {
        for s in scripts {
            if let Some(src) = s.source {
                sources.push(own.written_out(&s.form, "", src));
            }
        }
    }
    if let Ok(embedded) = records.embedded_scripts() {
        for (owner, context, src) in embedded {
            sources.push(own.written_out(&owner, &context, src));
        }
    }
    for src in &sources {
        for (actor_key, mv) in script_actor_moves(src) {
            if actor_key == "player" || actor_key == "playerref" {
                continue;
            }
            let Some((person, linked)) = actor_by_edid.get(&actor_key) else {
                continue;
            };
            match mv {
                ScriptMove::MoveTo(target_key) => {
                    if let Some(marker) = ref_by_edid.get(&target_key) {
                        push_claim(&mut out, marker.clone(), person.clone(), None);
                    }
                }
                ScriptMove::AddPackage(pkg_key) => {
                    if let Some(row) = pkg_by_edid.get(&pkg_key) {
                        let (hours, targets) = package_stay_targets(row, linked.as_deref());
                        for marker in targets {
                            push_claim(&mut out, marker, person.clone(), hours);
                        }
                    }
                }
            }
        }
    }
    (out, unconditional_targets)
}

/// The targets of the `player.MoveTo` calls of one script source, lowercase;
/// a comment (from `;`) holds none.
fn player_move_targets(source: &str) -> Vec<String> {
    source
        .lines()
        .flat_map(|line| {
            let code = line.split(';').next().unwrap_or("").to_ascii_lowercase();
            let words: Vec<String> = code
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect();
            words
                .windows(3)
                .filter(|w| (w[0] == "player" || w[0] == "playerref") && w[1] == "moveto")
                .map(|w| w[2].clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The hexes of a map's markers scripts send the player to
/// ([`map_builder::BuildOptions::arrival_markers`], contracts 14.16), on a
/// map rescaled above the default 70 units per hex: there source positions
/// apart share a hex, and people shifted to free ones may close the player
/// in. Empty at the default scale, whose maps stay as they are.
fn arrival_markers(map: &MapRun, player_destinations: &BTreeSet<String>) -> BTreeSet<(u8, i32)> {
    const DEFAULT_UNITS_PER_HEX: f64 = 70.0;
    if map.readability.units_per_hex <= DEFAULT_UNITS_PER_HEX + 1e-6 {
        return BTreeSet::new();
    }
    script_places(map, player_destinations)
}

/// The elevation and hex of each of a map's markers scripts send the player
/// to.
fn script_places(map: &MapRun, player_destinations: &BTreeSet<String>) -> BTreeSet<(u8, i32)> {
    let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) else {
        return BTreeSet::new();
    };
    map.references
        .iter()
        .filter(|r| !r.flags.deleted && r.transform.is_finite())
        .filter(|r| {
            r.editor_id
                .as_deref()
                .is_some_and(|id| player_destinations.contains(&id.to_ascii_lowercase()))
        })
        .filter_map(|r| {
            let [x, y, _] = r.transform.position;
            let hex = frame.hex_of_source(f64::from(x), f64::from(y))?;
            Some((marker_elevation(map, r), hex))
        })
        .collect()
}

fn active_taken_snapshots(
    placed_people: &PeoplePlaces,
    exclude_person: &str,
    hours: Option<u32>,
) -> Vec<BTreeSet<i32>> {
    let pick_unscheduled = |latest: bool| -> BTreeSet<i32> {
        let mut taken = BTreeSet::new();
        for (q, list) in placed_people {
            if q == exclude_person {
                continue;
            }
            let found = if latest {
                list.iter().rev().find(|&&(_, qh)| qh.is_none())
            } else {
                list.iter().find(|&&(_, qh)| qh.is_none())
            };
            if let Some(&(h, _)) = found {
                taken.insert(h);
            }
        }
        taken
    };
    let pick_at_hour = |hr: u32, latest: bool| -> BTreeSet<i32> {
        let bit = 1u32 << hr;
        let mut taken = BTreeSet::new();
        for (q, list) in placed_people {
            if q == exclude_person {
                continue;
            }
            let found = if latest {
                list.iter()
                    .rev()
                    .find(|&&(_, qh)| qh.is_some_and(|m| (m & bit) != 0))
                    .or_else(|| list.iter().rev().find(|&&(_, qh)| qh.is_none()))
            } else {
                list.iter()
                    .find(|&&(_, qh)| qh.is_some_and(|m| (m & bit) != 0))
                    .or_else(|| list.iter().find(|&&(_, qh)| qh.is_none()))
            };
            if let Some(&(h, _)) = found {
                taken.insert(h);
            }
        }
        taken
    };

    let mut snapshots: Vec<BTreeSet<i32>> = Vec::new();
    let push_unique = |snaps: &mut Vec<BTreeSet<i32>>, s: BTreeSet<i32>| {
        if !snaps.contains(&s) {
            snaps.push(s);
        }
    };

    let has_scheduled = placed_people
        .iter()
        .any(|(q, list)| q != exclude_person && list.iter().any(|&(_, qh)| qh.is_some()));
    if !has_scheduled {
        push_unique(&mut snapshots, pick_unscheduled(false));
        push_unique(&mut snapshots, pick_unscheduled(true));
        return snapshots;
    }
    let mask = hours.unwrap_or((1u32 << 24) - 1);
    let mut prev_active: Option<u32> = None;
    for hr in 0..24u32 {
        if (mask & (1u32 << hr)) == 0 {
            continue;
        }
        let mut sig = 0u32;
        for (q, list) in placed_people {
            if q != exclude_person {
                for &(_, qh) in list {
                    if let Some(m) = qh
                        && (m & (1u32 << hr)) != 0
                    {
                        sig = sig.wrapping_mul(31).wrapping_add(m);
                    }
                }
            }
        }
        if prev_active == Some(sig) {
            continue;
        }
        prev_active = Some(sig);
        push_unique(&mut snapshots, pick_at_hour(hr, false));
        push_unique(&mut snapshots, pick_at_hour(hr, true));
    }
    if snapshots.is_empty() {
        snapshots.push(BTreeSet::new());
    }
    snapshots
}

fn verdict_for_claims(
    walk: &[bool],
    base_needed: &BTreeSet<i32>,
    placed_people: &PeoplePlaces,
    all_people: &PeoplePlaces,
    claims: &[StayClaim],
    hex: i32,
) -> map_builder::CutVerdict {
    let mut worst = map_builder::CutVerdict::None;
    for claim in claims {
        let mut needed = base_needed.clone();
        for (q, list) in all_people {
            if q == &claim.person {
                continue;
            }
            for &(h, qh) in list {
                if hours_meet(claim.hours, qh) {
                    needed.insert(h);
                }
            }
        }
        for taken in active_taken_snapshots(placed_people, &claim.person, claim.hours) {
            match map_builder::classify_ground_cut(walk, &taken, &needed, hex) {
                map_builder::CutVerdict::Cuts => return map_builder::CutVerdict::Cuts,
                map_builder::CutVerdict::Spared => worst = map_builder::CutVerdict::Spared,
                map_builder::CutVerdict::None => {}
            }
        }
    }
    worst
}

#[allow(clippy::too_many_arguments)]
fn can_stand_without_cut(
    h: i32,
    walk: &[bool],
    occ: &[bool],
    claimed: &BTreeMap<i32, String>,
    arrival_hexes: &BTreeSet<i32>,
    base_needed: &BTreeSet<i32>,
    placed_people: &PeoplePlaces,
    all_people: &PeoplePlaces,
    claims: &[StayClaim],
) -> bool {
    const HEXES: usize = 40_000;
    if !(0..HEXES as i32).contains(&h)
        || !walk.get(h as usize).copied().unwrap_or(false)
        || occ[h as usize]
        || claimed.contains_key(&h)
        || arrival_hexes.contains(&h)
    {
        return false;
    }
    for claim in claims {
        for taken in active_taken_snapshots(placed_people, &claim.person, claim.hours) {
            if taken.contains(&h) {
                return false;
            }
        }
    }
    verdict_for_claims(walk, base_needed, placed_people, all_people, claims, h)
        != map_builder::CutVerdict::Cuts
}

#[allow(clippy::too_many_arguments)]
fn build_marker_static_occ(
    elevations: usize,
    objects: &[map_builder::ObjectRef],
    exits: &[crate::placements::ExitFact],
) -> Vec<Vec<bool>> {
    const HEXES: usize = 40_000;
    let mut occupied_static: Vec<Vec<bool>> = vec![vec![false; HEXES]; elevations];
    for exit in exits {
        let e = exit.elevation as usize;
        if let Some(occ) = occupied_static.get_mut(e) {
            if (0..HEXES as i32).contains(&exit.hex) {
                occ[exit.hex as usize] = true;
            }
            for &g in &exit.grids {
                if (0..HEXES as i32).contains(&g) {
                    occ[g as usize] = true;
                }
            }
        }
    }
    for obj in objects {
        // Items (`pid >> 24 == 0`) never block; hidden non-critters are
        // skipped, while hidden critters (`pid >> 24 == 1`) still reserve
        // their hex so a player/actor MoveTo marker never nudges onto an
        // initially-disabled critter that a script enables before arrival.
        if (obj.pid >> 24) == 0 || (obj.hidden && (obj.pid >> 24) != 1) {
            continue;
        }
        let e = obj.elevation as usize;
        if let Some(occ) = occupied_static.get_mut(e)
            && (0..HEXES as i32).contains(&obj.hex)
        {
            occ[obj.hex as usize] = true;
        }
    }
    occupied_static
}

/// Nudges active cell markers off blocked/occupied hexes on rescaled maps
/// (`units_per_hex > 70.0`), and keeps people's staying places from cutting a
/// floor's walkable ground between needed hexes (contracts 14.136).
///
/// When `allow_default_scale_cuts` is `false`, default-scale maps
/// (`units_per_hex <= 70.0`) are left completely untouched.
#[allow(clippy::too_many_arguments)]
fn place_markers_avoiding_cuts(
    units_per_hex: f64,
    positions: &mut [crate::placements::MarkerSpot],
    references: &[mir::Reference],
    walkable: &[Vec<bool>],
    objects: &[map_builder::ObjectRef],
    exits: &[crate::placements::ExitFact],
    frame: &map_builder::walk::Frame,
    referenced_keys: &BTreeSet<String>,
    linked_targets: &BTreeSet<String>,
    grouped_refs: &BTreeSet<String>,
    player_dest_refs: &BTreeSet<String>,
    arrival_hexes: &[BTreeSet<i32>],
    base_needed: &[BTreeSet<i32>],
    person_stay_places: &BTreeMap<String, Vec<StayClaim>>,
    placed_people: &mut [PeoplePlaces],
    allow_default_scale_cuts: bool,
) -> (Vec<String>, map_builder::PlaceCutCounts) {
    const DEFAULT_UNITS_PER_HEX: f64 = 70.0;
    const HEXES: usize = 40_000;
    let mut counts = map_builder::PlaceCutCounts::default();
    if walkable.is_empty() {
        return (Vec::new(), counts);
    }
    let rescaled = units_per_hex > DEFAULT_UNITS_PER_HEX + 1e-6;
    if !rescaled && !allow_default_scale_cuts {
        return (Vec::new(), counts);
    }
    let by_ref: BTreeMap<String, &mir::Reference> =
        references.iter().map(|r| (r.form.to_string(), r)).collect();
    let occupied_static = build_marker_static_occ(walkable.len(), objects, exits);
    let mut claimed: Vec<BTreeMap<i32, String>> = vec![BTreeMap::new(); walkable.len()];
    let mut moved_to: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); walkable.len()];
    let mut spot_notes: Vec<Option<String>> = vec![None; positions.len()];

    // Seed all_people with placed living critters plus every staying-place
    // marker's initial hex so other people's places count as needed hexes.
    let mut all_people: Vec<PeoplePlaces> = placed_people.to_vec();
    for spot in positions.iter() {
        if player_dest_refs.contains(&spot.reference) {
            continue;
        }
        let Some(claims) = person_stay_places.get(&spot.reference) else {
            continue;
        };
        let e = usize::from(spot.elevation);
        if let Some(by_p) = all_people.get_mut(e) {
            for claim in claims {
                by_p.entry(claim.person.clone())
                    .or_default()
                    .push((spot.hex, claim.hours));
            }
        }
    }

    let initial_standing: Vec<BTreeSet<i32>> = placed_people
        .iter()
        .map(|by_p| {
            by_p.values()
                .filter_map(|list| list.first().map(|&(h, _)| h))
                .collect()
        })
        .collect();

    // Reserve free, unblocked raw hexes of later-pass (non-FURN-staying)
    // relevant markers so furniture staying places placed in earlier passes
    // never steal a hex another relevant marker already stands on directly
    // (contracts 14.136).
    let mut unblocked_owners: Vec<BTreeMap<i32, usize>> = vec![BTreeMap::new(); walkable.len()];
    for (idx, spot) in positions.iter().enumerate() {
        let Some(r) = by_ref.get(&spot.reference).copied() else {
            continue;
        };
        let is_scenery = matches!(r.kind, mir::RefKind::Object)
            && r.base_kind
                .as_deref()
                .and_then(crate::placements::PlacedKind::from_signature)
                .is_none();
        if !is_scenery || grouped_refs.contains(&spot.reference) {
            continue;
        }
        let is_player_dest = player_dest_refs.contains(&spot.reference);
        let claims = if is_player_dest {
            None
        } else {
            person_stay_places.get(&spot.reference)
        };
        let is_furn_stay = claims.is_some() && r.base_kind.as_deref() == Some("FURN");
        if is_furn_stay || (!rescaled && claims.is_none()) {
            continue;
        }
        let is_relevant = claims.is_some()
            || r.linked_ref.is_some()
            || linked_targets.contains(&spot.reference)
            || referenced_keys.contains(&spot.reference);
        if !is_relevant {
            continue;
        }
        let e = usize::from(spot.elevation);
        let Some(walk) = walkable.get(e) else {
            continue;
        };
        let from = spot.hex;
        if (0..HEXES as i32).contains(&from)
            && walk.get(from as usize).copied().unwrap_or(false)
            && !occupied_static[e][from as usize]
        {
            unblocked_owners[e].entry(from).or_insert(idx);
        }
    }

    // Place standalone furniture staying places (no standing person beside
    // them) first, then furniture staying places beside a standing person,
    // then all other markers.
    for pass_id in [0u8, 1, 2] {
        for (idx, spot) in positions.iter_mut().enumerate() {
            let Some(r) = by_ref.get(&spot.reference).copied() else {
                continue;
            };
            let is_scenery = matches!(r.kind, mir::RefKind::Object)
                && r.base_kind
                    .as_deref()
                    .and_then(crate::placements::PlacedKind::from_signature)
                    .is_none();
            if !is_scenery || grouped_refs.contains(&spot.reference) {
                continue;
            }
            let is_player_dest = player_dest_refs.contains(&spot.reference);
            let claims = if is_player_dest {
                None
            } else {
                person_stay_places.get(&spot.reference)
            };
            let is_furn_stay = claims.is_some() && r.base_kind.as_deref() == Some("FURN");
            let e = usize::from(spot.elevation);
            let Some(walk) = walkable.get(e) else {
                continue;
            };
            let occ = &occupied_static[e];
            let from = spot.hex;
            let reserved_by_other = |h: i32, owners_e: &BTreeMap<i32, usize>| -> bool {
                pass_id < 2 && owners_e.get(&h).is_some_and(|&owner| owner != idx)
            };
            let target_xy = [
                f64::from(r.transform.position[0]),
                f64::from(r.transform.position[1]),
            ];
            let my_pass = if is_furn_stay {
                let probe_nat = if (0..HEXES as i32).contains(&from)
                    && walk.get(from as usize).copied().unwrap_or(false)
                    && !occ[from as usize]
                {
                    Some(from)
                } else if rescaled {
                    find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                        (0..HEXES as i32).contains(&h)
                            && walk.get(h as usize).copied().unwrap_or(false)
                            && !occ[h as usize]
                            && !unblocked_owners[e]
                                .get(&h)
                                .is_some_and(|&owner| owner != idx)
                    })
                    .map(|(to, _)| to)
                } else {
                    Some(from)
                };
                let adj_standing = probe_nat.is_some_and(|nat_h| {
                    map_builder::walk::neighbours(nat_h)
                        .into_iter()
                        .any(|nb| initial_standing[e].contains(&nb))
                });
                u8::from(adj_standing)
            } else {
                2
            };
            if my_pass != pass_id {
                continue;
            }
            let is_relevant = claims.is_some()
                || r.linked_ref.is_some()
                || linked_targets.contains(&spot.reference)
                || referenced_keys.contains(&spot.reference);
            if !is_relevant {
                continue;
            }
            let arr = arrival_hexes.get(e).map_or(&EMPTY_HEXES, |s| s);
            let need = base_needed.get(e).map_or(&EMPTY_HEXES, |s| s);
            let is_free = |h: i32,
                           claimed_e: &BTreeMap<i32, String>,
                           owners_e: &BTreeMap<i32, usize>|
             -> bool {
                (0..HEXES as i32).contains(&h)
                    && walk.get(h as usize).copied().unwrap_or(false)
                    && !occ[h as usize]
                    && !claimed_e.contains_key(&h)
                    && !reserved_by_other(h, owners_e)
            };
            let label = match &r.editor_id {
                Some(eid) if !eid.is_empty() => format!("{} ({eid})", spot.reference),
                _ => spot.reference.clone(),
            };

            if !rescaled {
                if let Some(claims) = claims
                    && (0..HEXES as i32).contains(&from)
                    && walk.get(from as usize).copied().unwrap_or(false)
                {
                    let collides_moved = moved_to[e].contains(&from);
                    let verdict = verdict_for_claims(
                        walk,
                        need,
                        &placed_people[e],
                        &all_people[e],
                        claims,
                        from,
                    );
                    if !collides_moved && verdict != map_builder::CutVerdict::Cuts {
                        if verdict == map_builder::CutVerdict::Spared {
                            counts.spared += 1;
                        }
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((from, claim.hours));
                        }
                    } else if let Some((safe_hex, _)) =
                        find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                            !reserved_by_other(h, &unblocked_owners[e])
                                && can_stand_without_cut(
                                    h,
                                    walk,
                                    occ,
                                    &claimed[e],
                                    arr,
                                    need,
                                    &placed_people[e],
                                    &all_people[e],
                                    claims,
                                )
                        })
                    {
                        spot.hex = safe_hex;
                        claimed[e].insert(safe_hex, spot.reference.clone());
                        moved_to[e].insert(safe_hex);
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((safe_hex, claim.hours));
                            if let Some(list) = all_people[e].get_mut(&claim.person)
                                && let Some(entry) = list
                                    .iter_mut()
                                    .find(|entry| entry.0 == from && entry.1 == claim.hours)
                            {
                                entry.0 = safe_hex;
                            }
                        }
                        counts.moved += 1;
                        let steps =
                            vault_formats::geometry::HexGrid::lattice_distance(from, safe_hex)
                                .unwrap_or(0);
                        spot_notes[idx] = Some(format!(
                            "marker {label} on elevation {e}: hex {from} -> {safe_hex} (kept walkable ground in one piece, {steps} step(s))"
                        ));
                    } else {
                        counts.kept += 1;
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((from, claim.hours));
                        }
                        spot_notes[idx] = Some(format!(
                            "marker {label} on elevation {e}: kept on hex {from} (cuts walkable ground; no free hex avoids it)"
                        ));
                    }
                }
                continue;
            }

            if let Some(claims) = claims {
                let nat = if is_free(from, &claimed[e], &unblocked_owners[e]) {
                    Some((from, 0u32, None))
                } else {
                    let reason = if let Some(prev) = claimed[e].get(&from) {
                        format!("collides with {prev}")
                    } else {
                        "blocked hex".to_owned()
                    };
                    find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                        is_free(h, &claimed[e], &unblocked_owners[e])
                    })
                    .map(|(to, steps)| (to, steps, Some(reason)))
                };
                if let Some((nat_hex, nat_steps, nudge_reason)) = nat {
                    let verdict = verdict_for_claims(
                        walk,
                        need,
                        &placed_people[e],
                        &all_people[e],
                        claims,
                        nat_hex,
                    );
                    if verdict != map_builder::CutVerdict::Cuts {
                        spot.hex = nat_hex;
                        claimed[e].insert(nat_hex, spot.reference.clone());
                        if verdict == map_builder::CutVerdict::Spared {
                            counts.spared += 1;
                        }
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((nat_hex, claim.hours));
                            if nat_hex != from
                                && let Some(list) = all_people[e].get_mut(&claim.person)
                                && let Some(entry) = list
                                    .iter_mut()
                                    .find(|entry| entry.0 == from && entry.1 == claim.hours)
                            {
                                entry.0 = nat_hex;
                            }
                        }
                        if let Some(reason) = nudge_reason {
                            spot_notes[idx] = Some(format!(
                                "marker {label} on elevation {e}: hex {from} -> {nat_hex} ({reason}, {nat_steps} step(s))"
                            ));
                        }
                    } else if let Some((safe_hex, _)) =
                        find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                            !reserved_by_other(h, &unblocked_owners[e])
                                && can_stand_without_cut(
                                    h,
                                    walk,
                                    occ,
                                    &claimed[e],
                                    arr,
                                    need,
                                    &placed_people[e],
                                    &all_people[e],
                                    claims,
                                )
                        })
                    {
                        spot.hex = safe_hex;
                        claimed[e].insert(safe_hex, spot.reference.clone());
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((safe_hex, claim.hours));
                            if let Some(list) = all_people[e].get_mut(&claim.person)
                                && let Some(entry) = list
                                    .iter_mut()
                                    .find(|entry| entry.0 == from && entry.1 == claim.hours)
                            {
                                entry.0 = safe_hex;
                            }
                        }
                        counts.moved += 1;
                        let steps =
                            vault_formats::geometry::HexGrid::lattice_distance(from, safe_hex)
                                .unwrap_or(0);
                        spot_notes[idx] = Some(format!(
                            "marker {label} on elevation {e}: hex {from} -> {safe_hex} (kept walkable ground in one piece, {steps} step(s))"
                        ));
                    } else {
                        spot.hex = nat_hex;
                        claimed[e].insert(nat_hex, spot.reference.clone());
                        for claim in claims {
                            placed_people[e]
                                .entry(claim.person.clone())
                                .or_default()
                                .push((nat_hex, claim.hours));
                        }
                        counts.kept += 1;
                        spot_notes[idx] = Some(format!(
                            "marker {label} on elevation {e}: kept on hex {nat_hex} (cuts walkable ground; no free hex avoids it)"
                        ));
                    }
                }
            } else if is_free(from, &claimed[e], &unblocked_owners[e]) {
                claimed[e].insert(from, spot.reference.clone());
            } else {
                let reason = if let Some(prev) = claimed[e].get(&from) {
                    format!("collides with {prev}")
                } else {
                    "blocked hex".to_owned()
                };
                if let Some((to, steps)) =
                    find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                        is_free(h, &claimed[e], &unblocked_owners[e])
                    })
                {
                    spot.hex = to;
                    claimed[e].insert(to, spot.reference.clone());
                    spot_notes[idx] = Some(format!(
                        "marker {label} on elevation {e}: hex {from} -> {to} ({reason}, {steps} step(s))"
                    ));
                }
            }
        }
    }
    let notes: Vec<String> = spot_notes.into_iter().flatten().collect();
    (notes, counts)
}

static EMPTY_HEXES: BTreeSet<i32> = BTreeSet::new();

/// Checks out-of-window package staying markers after `off_the_rim` so none
/// cuts a floor's walkable ground between needed hexes.
#[allow(clippy::too_many_arguments)]
fn avoid_cuts_on_outside_markers(
    units_per_hex: f64,
    outside: &mut [crate::placements::OutsideSpot],
    walkable: &[Vec<bool>],
    objects: &[map_builder::ObjectRef],
    exits: &[crate::placements::ExitFact],
    frame: &map_builder::walk::Frame,
    player_dest_refs: &BTreeSet<String>,
    arrival_hexes: &[BTreeSet<i32>],
    base_needed: &[BTreeSet<i32>],
    person_stay_places: &BTreeMap<String, Vec<StayClaim>>,
    placed_people: &mut [PeoplePlaces],
    allow_default_scale_cuts: bool,
) -> (Vec<String>, map_builder::PlaceCutCounts) {
    const DEFAULT_UNITS_PER_HEX: f64 = 70.0;
    let mut notes = Vec::new();
    let mut counts = map_builder::PlaceCutCounts::default();
    if outside.is_empty() || walkable.is_empty() {
        return (notes, counts);
    }
    let rescaled = units_per_hex > DEFAULT_UNITS_PER_HEX + 1e-6;
    if !rescaled && !allow_default_scale_cuts {
        return (notes, counts);
    }
    let occupied_static = build_marker_static_occ(walkable.len(), objects, exits);
    let mut claimed: Vec<BTreeMap<i32, String>> = vec![BTreeMap::new(); walkable.len()];
    let mut all_people: Vec<PeoplePlaces> = placed_people.to_vec();
    for out in outside.iter() {
        if player_dest_refs.contains(&out.spot.reference) {
            continue;
        }
        let Some(claims) = person_stay_places.get(&out.spot.reference) else {
            continue;
        };
        let e = usize::from(out.spot.elevation);
        if let Some(by_p) = all_people.get_mut(e) {
            for claim in claims {
                by_p.entry(claim.person.clone())
                    .or_default()
                    .push((out.spot.hex, claim.hours));
            }
        }
    }
    for out in outside.iter_mut() {
        if player_dest_refs.contains(&out.spot.reference) {
            continue;
        }
        let Some(claims) = person_stay_places.get(&out.spot.reference) else {
            continue;
        };
        let e = usize::from(out.spot.elevation);
        let Some(walk) = walkable.get(e) else {
            continue;
        };
        let arr = arrival_hexes.get(e).map_or(&EMPTY_HEXES, |s| s);
        let need = base_needed.get(e).map_or(&EMPTY_HEXES, |s| s);
        let from = out.spot.hex;
        let verdict =
            verdict_for_claims(walk, need, &placed_people[e], &all_people[e], claims, from);
        if verdict != map_builder::CutVerdict::Cuts {
            if verdict == map_builder::CutVerdict::Spared {
                counts.spared += 1;
            }
            if walk.get(from as usize).copied().unwrap_or(false) {
                for claim in claims {
                    placed_people[e]
                        .entry(claim.person.clone())
                        .or_default()
                        .push((from, claim.hours));
                }
            }
            continue;
        }
        let target_xy = frame
            .hex_centre_tile(from)
            .map(|tile| frame.source_of_tile(tile))
            .unwrap_or([0.0, 0.0]);
        if let Some((safe_hex, _)) =
            find_nearest_free_marker_hex_with(from, walk, frame, target_xy, |h| {
                can_stand_without_cut(
                    h,
                    walk,
                    &occupied_static[e],
                    &claimed[e],
                    arr,
                    need,
                    &placed_people[e],
                    &all_people[e],
                    claims,
                )
            })
        {
            out.spot.hex = safe_hex;
            claimed[e].insert(safe_hex, out.spot.reference.clone());
            for claim in claims {
                placed_people[e]
                    .entry(claim.person.clone())
                    .or_default()
                    .push((safe_hex, claim.hours));
                if let Some(list) = all_people[e].get_mut(&claim.person)
                    && let Some(entry) = list
                        .iter_mut()
                        .find(|entry| entry.0 == from && entry.1 == claim.hours)
                {
                    entry.0 = safe_hex;
                }
            }
            counts.moved += 1;
            let steps =
                vault_formats::geometry::HexGrid::lattice_distance(from, safe_hex).unwrap_or(0);
            notes.push(format!(
                "marker {} on elevation {e}: hex {from} -> {safe_hex} (kept walkable ground in one piece, {steps} step(s))",
                out.spot.reference
            ));
        } else {
            for claim in claims {
                placed_people[e]
                    .entry(claim.person.clone())
                    .or_default()
                    .push((from, claim.hours));
            }
            counts.kept += 1;
            notes.push(format!(
                "marker {} on elevation {e}: kept on hex {from} (cuts walkable ground; no free hex avoids it)",
                out.spot.reference
            ));
        }
    }
    (notes, counts)
}

/// Euclidean distance from source point `(x, y)` to a [`MapWindow`] rectangle
/// (`0.0` when inside or on the boundary).
fn distance_to_window(window: &MapWindow, x: f32, y: f32) -> f64 {
    let dx = if x < window.x_west {
        f64::from(window.x_west - x)
    } else if x > window.x_west + window.size {
        f64::from(x - (window.x_west + window.size))
    } else {
        0.0
    };
    let y_south = window.y_north - window.size;
    let dy = if y < y_south {
        f64::from(y_south - y)
    } else if y > window.y_north {
        f64::from(y - window.y_north)
    } else {
        0.0
    };
    dx.hypot(dy)
}

/// Assigns unclipped cell markers (scenery references named by a script, quest,
/// or package that sit outside every map's clipped `MapWindow`) to the single
/// closest eligible map whose loaded cells contain them.
///
/// Interiors accept any out-of-window distance within the cell; exteriors
/// require the marker to sit within one source cell (`mir::CELL_UNITS`) of the
/// window edge so distant cell corners are never claimed across unrelated areas.
fn assign_out_of_window_markers<'a>(
    maps: &'a [MapRun],
    known: &BTreeSet<String>,
    referenced_keys: &BTreeSet<String>,
    grouped_refs: &BTreeSet<String>,
) -> Vec<Vec<&'a mir::Reference>> {
    let max_exterior_dist = f64::from(mir::CELL_UNITS);
    let mut best: BTreeMap<String, (usize, f64, &'a mir::Reference)> = BTreeMap::new();
    for (m, map) in maps.iter().enumerate() {
        let eligible = map.district.as_ref().is_none_or(|d| d.index == 0)
            && map
                .hub
                .as_ref()
                .is_none_or(|h| h.level.is_none_or(|l| l == h.lowest));
        if !eligible {
            continue;
        }
        for r in map.cells.iter().flat_map(|c| &c.references) {
            if r.flags.deleted || r.trigger_volume || !r.transform.is_finite() {
                continue;
            }
            if r.enable_parent.is_some() {
                continue;
            }
            let is_scenery = matches!(r.kind, mir::RefKind::Object)
                && r.base_kind
                    .as_deref()
                    .and_then(crate::placements::PlacedKind::from_signature)
                    .is_none();
            if !is_scenery {
                continue;
            }
            let key = r.form.to_string();
            if known.contains(&key)
                || !referenced_keys.contains(&key)
                || grouped_refs.contains(&key)
            {
                continue;
            }
            let [x, y, _] = r.transform.position;
            let dist = distance_to_window(&map.window, x, y);
            if map.interior.is_none() && dist > max_exterior_dist {
                continue;
            }
            match best.get(&key) {
                Some(&(prev_m, prev_dist, _))
                    if prev_dist < dist || ((prev_dist - dist).abs() <= 1e-6 && prev_m < m) => {}
                _ => {
                    best.insert(key, (m, dist, r));
                }
            }
        }
    }
    let mut per_map: Vec<Vec<&'a mir::Reference>> = vec![Vec::new(); maps.len()];
    for (_, (m, _, r)) in best {
        per_map[m].push(r);
    }
    per_map
}

/// Snaps an out-of-window source point `(x, y)` onto the nearest walkable hex
/// on `want_elev` (or elevation 0 if `want_elev` has no walkable hexes),
/// measured in ground-plane tile space.
fn snap_out_of_window_marker_hex(
    frame: &map_builder::walk::Frame,
    walkable: &[Vec<bool>],
    want_elev: u8,
    x: f64,
    y: f64,
) -> Option<(u8, i32)> {
    let target_tile = frame.tile_of_source(x, y);
    let mut elev_order = Vec::with_capacity(walkable.len());
    if usize::from(want_elev) < walkable.len() {
        elev_order.push(want_elev);
    }
    for e in 0..walkable.len() {
        let e = e as u8;
        if !elev_order.contains(&e) {
            elev_order.push(e);
        }
    }
    for elev in elev_order {
        let mask = &walkable[usize::from(elev)];
        let mut best: Option<(f64, i32)> = None;
        for (idx, &ok) in mask.iter().enumerate() {
            if !ok {
                continue;
            }
            let hex = idx as i32;
            let Some(tile) = frame.hex_centre_tile(hex) else {
                continue;
            };
            let d2 = (tile[0] - target_tile[0]).powi(2) + (tile[1] - target_tile[1]).powi(2);
            if best.is_none_or(|(b_d2, b_hex)| d2 < b_d2 || (d2 == b_d2 && hex < b_hex)) {
                best = Some((d2, hex));
            }
        }
        if let Some((_, hex)) = best {
            return Some((elev, hex));
        }
    }
    None
}

fn find_nearest_free_marker_hex_with(
    from: i32,
    walk: &[bool],
    frame: &map_builder::walk::Frame,
    target_xy: [f64; 2],
    is_free: impl Fn(i32) -> bool,
) -> Option<(i32, u32)> {
    const HEXES: usize = 40_000;
    if !(0..HEXES as i32).contains(&from) {
        return None;
    }
    let bfs = |stay_walkable: bool| -> Option<(i32, u32)> {
        let mut seen = vec![false; HEXES];
        let mut queue = std::collections::VecDeque::new();
        seen[from as usize] = true;
        queue.push_back((from, 0u32));
        let mut best_dist: Option<u32> = None;
        let mut candidates: Vec<i32> = Vec::new();
        while let Some((cur, dist)) = queue.pop_front() {
            if let Some(limit) = best_dist
                && dist >= limit
            {
                continue;
            }
            let expand =
                dist == 0 || !stay_walkable || walk.get(cur as usize).copied().unwrap_or(false);
            if !expand {
                continue;
            }
            let next_dist = dist + 1;
            for next in map_builder::walk::neighbours(cur) {
                let idx = next as usize;
                if seen[idx] {
                    continue;
                }
                seen[idx] = true;
                if is_free(next) {
                    best_dist = Some(next_dist);
                    candidates.push(next);
                } else if best_dist.is_none() {
                    queue.push_back((next, next_dist));
                }
            }
        }
        let d = best_dist?;
        let best = candidates.into_iter().min_by(|&a, &b| {
            let dist_sq = |h: i32| -> f64 {
                frame
                    .hex_centre_tile(h)
                    .map(|tile| {
                        let [sx, sy] = frame.source_of_tile(tile);
                        let dx = sx - target_xy[0];
                        let dy = sy - target_xy[1];
                        dx * dx + dy * dy
                    })
                    .unwrap_or(f64::INFINITY)
            };
            dist_sq(a).total_cmp(&dist_sq(b)).then_with(|| a.cmp(&b))
        })?;
        Some((best, d))
    };
    bfs(true).or_else(|| bfs(false))
}

#[allow(clippy::too_many_arguments)]
fn report_text(
    inputs: &Inputs,
    layer: &LayerSpec,
    plan: &Plan,
    built: &map_builder::BuiltLayer,
    budgets: &Budgets,
    verified: &map_builder::VerifyReport,
    links: &map_builder::LinkCheck,
    catalogue: Option<&crate::catalogue::CatalogueReport>,
    critter_art: &[map_builder::CritterArt],
    presence_notes: &[String],
    marker_nudge_notes: &[Vec<String>],
    marker_cut_counts: &[map_builder::PlaceCutCounts],
    redirected: usize,
    seconds: f64,
) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "# Map report: {} (layer)\n", layer.name);
    let _ = writeln!(
        text,
        "Game: {} (`{}`); slicer pattern profile `{}`.\n",
        inputs.game.display_name(),
        inputs.game.id(),
        crate::source::short_id(inputs.game)
    );
    let _ = writeln!(text, "## Layer\n");
    let _ = writeln!(
        text,
        "{} maps, {} stub maps, built in one layer ({}). Start map: `{}`.\n",
        built.maps.len(),
        built.stubs.len(),
        if inputs.standalone {
            "standalone: the walls and tiles lists replace Fallout 2's"
        } else {
            "extending Fallout 2's lists"
        },
        built.maps[0].file
    );
    let _ = writeln!(
        text,
        "| map | number | elevations | entrance | walkable per elevation | people per elevation | links | doors kept as stubs |\n|---|---:|---:|---|---|---|---:|---:|"
    );
    for map in &built.maps {
        let walkable: Vec<String> = map
            .elevations
            .iter()
            .map(|e| e.walk.walkable.to_string())
            .collect();
        let people: Vec<String> = map
            .elevations
            .iter()
            .map(|e| e.critters.len().to_string())
            .collect();
        let _ = writeln!(
            text,
            "| `{}` | {} | {} | hex {} on elevation {} | {} | {} | {} | {} |",
            map.file,
            map.number,
            map.elevations.len(),
            map.report.entry_hex,
            map.entrance_elevation,
            walkable.join(" / "),
            people.join(" / "),
            map.links.len(),
            map.report.exits.len()
        );
    }
    let mut total_cuts = map_builder::PlaceCutCounts::default();
    for (m, map) in built.maps.iter().enumerate() {
        total_cuts.add(map.places_off_cuts);
        if let Some(&mc) = marker_cut_counts.get(m) {
            total_cuts.add(mc);
        }
    }
    let _ = writeln!(
        text,
        "\nPlaces off ground cuts: {} moved to keep walkable ground in one piece, {} kept where no free hex avoids a cut, {} spared.",
        total_cuts.moved, total_cuts.kept, total_cuts.spared
    );
    let pieces = layer_pieces(built);
    if !pieces.is_empty() {
        let _ = writeln!(
            text,
            "\n### Ground in more than one piece\n\nPieces of at least {LARGE_PIECE} hexes with \
             somebody on them, to which neither the floor's main ground nor a link leads. After a \
             window was moved, compare with the build before.\n"
        );
        for piece in &pieces {
            let _ = writeln!(text, "- {piece}");
        }
    }
    let _ = writeln!(text, "\n### Links\n");
    let mut both = 0;
    let mut one_way = 0;
    for map in &built.maps {
        for link in &map.links {
            if link.returns {
                both += 1;
            } else {
                one_way += 1;
            }
            let kind = match link.kind {
                map_builder::LinkKind::Door => "door",
                map_builder::LinkKind::Stairs => "stairs",
                map_builder::LinkKind::Seam => "seam",
            };
            let _ = writeln!(
                text,
                "- {kind} {} on `{}` elevation {}{}: {} grids {} steps out -> `{}` (map {}) elevation {} hex {}; {}",
                link.from,
                map.file,
                link.elevation,
                link.door_hex.map_or(String::new(), |h| format!(" hex {h}")),
                link.grid_hexes.len(),
                link.grid_steps,
                link.to_file,
                link.to_number,
                link.to_elevation,
                link.to_hex,
                match (&link.why_one_way, link.returns) {
                    (_, true) => "both ways".to_owned(),
                    (Some(why), false) => format!("ONE WAY: {why}"),
                    (None, false) => "ONE WAY".to_owned(),
                }
            );
        }
    }
    let _ = writeln!(
        text,
        "\nLink ends: {both} with a way back, {one_way} one way. `verify_links`: {} grids checked, {} links between map elevations, {} one way{}.\n",
        links.grids,
        links.links,
        links.one_way.len(),
        if links.one_way.is_empty() {
            String::new()
        } else {
            format!(": {}", links.one_way.join("; "))
        }
    );
    if redirected > 0 {
        let _ = writeln!(
            text,
            "{redirected} teleports named a cell no map is built from (a persistent cell) and were \
             pointed at the cell their partner door was extracted into.\n"
        );
    }
    let _ = writeln!(text, "Stubs (doors leading outside the build):\n");
    if built.stubs.is_empty() {
        let _ = writeln!(text, "- none");
    }
    for (file, number) in &built.stubs {
        let _ = writeln!(text, "- `{file}` (map {number})");
    }
    let _ = writeln!(text, "\n### Art budget, per map and elevation\n");
    let _ = writeln!(text, "{}", budget_text(plan, budgets));
    let _ = writeln!(
        text,
        "Shares are in proportion to the slicer's estimate (floor tiles: to each elevation's floor), \
         largest remainder; the budget column is the share plus what the runs sliced before left \
         unused (interiors first, then the levels above an exterior's ground, its ground level \
         last; tiles smallest first).\n"
    );
    if let Some(map) = built.maps.first() {
        let report = &map.report;
        map::write_list_section(&mut text, budgets, report, verified);
        let rows: Vec<map::FidRow> = plan
            .maps
            .iter()
            .flat_map(|m| m.runs.iter())
            .map(|run| {
                map::FidRow::of(
                    run.label.clone(),
                    run.sliced.as_ref().expect("sliced above"),
                    run.ground.as_ref().map_or(0, |g| g.tiles.len()),
                )
            })
            .collect();
        map::write_fid_budget(&mut text, &rows, &report.art_lists);
        write_tile_reserve(&mut text, plan, budgets);
    }
    {
        let dials: Vec<map::ReadabilityRow<'_>> = plan
            .maps
            .iter()
            .zip(&built.maps)
            .map(|(m, b)| {
                (
                    m.stem.as_str(),
                    &m.readability,
                    &m.clip,
                    b.walkable.iter().map(|w| &w[..]).collect(),
                    m.view_fit.as_ref(),
                )
            })
            .collect();
        map::write_readability_section(&mut text, &dials, &inputs.calibration);
    }
    {
        let groups: Vec<(&str, &map::GroupsReport, &map_builder::BuildReport)> = plan
            .maps
            .iter()
            .zip(&built.maps)
            .map(|(map, built)| (map.stem.as_str(), &map.groups, &built.report))
            .collect();
        map::write_groups_section(
            &mut text,
            inputs.enable_groups_on() || layer.presence_copies,
            &groups,
        );
        for note in presence_notes {
            let _ = writeln!(text, "- presence copies: {note}");
        }
        if !presence_notes.is_empty() {
            let _ = writeln!(text);
        }
    }
    map::write_loot_section(&mut text, built.loot.as_ref(), catalogue);
    let _ = writeln!(text, "## Characters\n");
    if let Some(map) = built.maps.first() {
        map::write_critter_art(&mut text, &map.report, critter_art);
    }
    let _ = writeln!(text, "\nBuilt in {seconds:.0} s.\n");

    for (m, map) in plan.maps.iter().enumerate() {
        let b = &built.maps[m];
        let _ = writeln!(text, "# Map `{}` (map {})\n", b.file, b.number);
        let _ = writeln!(
            text,
            "Slice `{}`; window {} units square, north-west corner at ({}, {}).\n",
            map.inputs.slice.name, map.window.size, map.window.x_west, map.window.y_north
        );
        if !map.split_lines.is_empty() {
            let _ = writeln!(
                text,
                "## {}\n",
                if map.interior.is_some() {
                    "Storeys"
                } else {
                    "Levels"
                }
            );
            for line in &map.split_lines {
                let _ = writeln!(text, "- {line}");
            }
            let _ = writeln!(text);
        }
        for line in b.interior_summary() {
            let _ = writeln!(text, "- {line}");
        }
        if !b.report.interior_summary().is_empty() {
            let _ = writeln!(text);
        }
        if let Some(notes) = marker_nudge_notes.get(m).filter(|n| !n.is_empty()) {
            let _ = writeln!(text, "## Markers\n");
            for line in notes {
                let _ = writeln!(text, "- {line}");
            }
            let _ = writeln!(text);
        }
        for (e, run) in map.runs.iter().enumerate() {
            let sliced = run.sliced.as_ref().expect("sliced above");
            let _ = writeln!(text, "## Elevation {} ({})\n", run.elevation, run.what);
            if run.doors_demoted > 0 {
                let _ = writeln!(
                    text,
                    "- {} placements of doors of other elevations left out here",
                    run.doors_demoted
                );
            }
            if let Some(report) = b.elevations.get(e) {
                elevation_reach(&mut text, report);
            }
            let _ = writeln!(text);
            if let (Some(scene), Some(build)) = (&map.interior, &run.interior) {
                let _ = writeln!(
                    text,
                    "- floor z {:.1}, walk band {:.0} to {:.0}",
                    build.floor_z,
                    build.band()[0],
                    build.band()[1]
                );
                if let Some(i) = &sliced.report.interior {
                    let s = &i.settings;
                    let _ = writeln!(
                        text,
                        "- cut {} above the floor; floor baked: {} triangles, {} hexes; left out: {} above the cut, {} hanging, {} below the floor",
                        s.cut_height,
                        i.floor_triangles,
                        i.floor_hexes.len(),
                        i.above_cut,
                        i.hanging,
                        i.below_floor
                    );
                }
                let _ = scene;
            }
            if map.readability.foreground_kerb_narrow.is_some()
                && let Some(d) = &sliced.report.declutter
            {
                let _ = writeln!(
                    text,
                    "- cutaway on this elevation: {} of {} strips cut, {} of them to the narrow-walkway kerb\n",
                    d.cutaway.strips_cut, d.cutaway.strips_considered, d.cutaway.strips_narrow
                );
            }
            let _ = writeln!(text, "### Art budget\n\n```\n{}\n```\n", sliced.report);
            map::write_slicer_sections(&mut text, sliced);
            if let Some(ground) = &run.ground {
                map::write_ground_section(&mut text, &ground.stats);
            }
            map::write_open_section(
                &mut text,
                &run.open,
                map.build_options.protected_hexes.len(),
            );
        }
        if m == 0 || map.declutter.profile != "off" {
            let first = map.runs[0].sliced.as_ref().expect("sliced above");
            map::write_declutter_section(
                &mut text,
                &map.declutter,
                first,
                map.readability.foreground_kerb_narrow,
            );
        }
        let _ = writeln!(text, "## Readability\n");
        for line in b.report.readability_summary() {
            let _ = writeln!(text, "- {line}");
        }
        let _ = writeln!(text, "\n## Furniture\n");
        if !map.footprints_on {
            let _ = writeln!(
                text,
                "- footprints off (slice key `footprints = true` turns them on)"
            );
        }
        for line in b.furniture.summary() {
            let _ = writeln!(text, "- {line}");
        }
        let _ = writeln!(text, "\n## Exits and links\n");
        for exit in &b.report.exits {
            let _ = writeln!(
                text,
                "- door {} at hex {} leads to the stub `{}` (map {}); grids {} steps out on {:?}; returns to hex {}",
                exit.door,
                exit.door_hex,
                exit.stub_file,
                exit.stub_number,
                exit.grid_steps,
                exit.grid_hexes,
                exit.return_hex
            );
        }
        for line in b.link_lines() {
            let _ = writeln!(text, "- {line}");
        }
        for skipped in &b.report.skipped_teleports {
            let _ = writeln!(
                text,
                "- door {} not converted: {}",
                skipped.door, skipped.reason
            );
        }
        let _ = writeln!(text, "\n## People\n");
        for (c, e) in b.report.critters.iter().zip(&b.critter_elevations) {
            let _ = writeln!(
                text,
                "- {} ({}) on elevation {e} hex {}, facing {}, moved {} steps",
                map.critters[c.index].name, c.reference, c.hex, c.orientation, c.steps
            );
        }
        for skipped in &b.report.skipped_critters {
            let _ = writeln!(
                text,
                "- {} ({}) not placed: {}",
                map.critters[skipped.index].name, skipped.reference, skipped.reason
            );
        }
        for person in &map.people_skipped {
            let _ = writeln!(
                text,
                "- {} ({}): {}",
                person.name, person.reference, person.reason
            );
        }
        for line in b.report.critters_summary() {
            let _ = writeln!(text, "- {line}");
        }
        let mut map_cuts = b.places_off_cuts;
        if let Some(&mc) = marker_cut_counts.get(m) {
            map_cuts.add(mc);
        }
        let _ = writeln!(
            text,
            "- places off ground cuts: {} moved to keep walkable ground in one piece, {} kept where no free hex avoids a cut, {} spared",
            map_cuts.moved, map_cuts.kept, map_cuts.spared
        );
        let _ = writeln!(text, "\n## Notes\n");
        for note in &b.report.notes {
            let _ = writeln!(text, "- {note}");
        }
        let _ = writeln!(text);
    }
    let _ = writeln!(
        text,
        "# Parsed back through vault-formats\n\n```\n{verified:#?}\n```"
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_large_pieces_of_cut_off_ground_with_people_are_named() {
        // Four fields, a wall of one row between any two: rows 10 to 19 (the
        // main ground), 21 to 23 (somebody on it), 25 to 27 (nobody), 29 to
        // 31 (a link arrives).
        let mut walkable = vec![false; 40_000];
        for rows in [10..20, 21..24, 25..28, 29..32] {
            for row in rows {
                for column in 5..195 {
                    walkable[row * 200 + column] = true;
                }
            }
        }
        let people = [
            ("p:1", 11 * 200 + 50),
            ("p:2", 22 * 200 + 50),
            ("p:3", 30 * 200 + 50),
        ];
        let entered = [10 * 200 + 5, 30 * 200 + 90];
        let said = large_pieces("`a.map` elevation 0", &walkable, &entered, &people);
        assert_eq!(
            said,
            [(
                570,
                "`a.map` elevation 0: 570 hexes at 4205, with p:2".to_owned()
            )]
        );
    }

    #[test]
    fn a_moved_landing_keeps_to_the_volumes_of_its_reference() {
        let spot = |hex: i32, radius: Option<u32>| crate::placements::TriggerSpot {
            reference: format!("t:{hex}"),
            elevation: 0,
            hex,
            shape: None,
            radius,
            sides: None,
            outside: Vec::new(),
            passed: Vec::new(),
            storeys: Vec::new(),
        };
        let at = |c: i32| 100 * 200 + c;
        let volumes = LandingVolumes {
            around: vec![spot(at(50), Some(6)), spot(at(52), Some(6))],
            other: vec![spot(at(57), Some(1))],
        };
        // In both, and in neither only half.
        assert!(volumes.keep(at(54)));
        assert!(!volumes.keep(at(45)), "in the first only");
        // Not into one that lies beside the reference.
        assert!(!volumes.keep(at(56)));
        // A volume of unknown size covers nothing.
        assert!(!covers(&spot(at(50), None), at(50)));
    }

    #[test]
    fn nobody_is_put_down_on_an_island() {
        let mut walkable = vec![false; 40_000];
        let row = |r: i32, columns: std::ops::Range<i32>| columns.map(move |c| r * 200 + c);
        // A field, and a pocket apart from it.
        let field: BTreeSet<i32> = (100..104).flat_map(|r| row(r, 90..110)).collect();
        let pocket: BTreeSet<i32> = row(120, 100..103).collect();
        for hex in field.iter().chain(&pocket) {
            walkable[*hex as usize] = true;
        }
        // On the entry's elevation: the entry's own ground, however small.
        assert_eq!(joined_ground(&walkable, Some(100 * 200 + 95)), field);
        assert_eq!(joined_ground(&walkable, Some(120 * 200 + 101)), pocket);
        // Along the map's edge nobody walks from one piece to the next.
        let mut rim = vec![false; 40_000];
        let left: BTreeSet<i32> = (0..3).flat_map(|r| row(r, 90..100)).collect();
        let right: BTreeSet<i32> = (0..3).flat_map(|r| row(r, 105..110)).collect();
        for hex in left.iter().chain(&right).copied().chain(row(0, 100..105)) {
            rim[hex as usize] = true;
        }
        let ground = joined_ground(&rim, Some(2 * 200 + 95));
        assert!(ground.contains(&(200 + 91)) && !ground.contains(&(200 + 107)));
        // On another: the piece that is most of it, or none.
        assert_eq!(joined_ground(&walkable, None), field);
        let mut parts = vec![false; 40_000];
        for r in [60, 80, 100] {
            for hex in row(r, 100..110) {
                parts[hex as usize] = true;
            }
        }
        assert!(joined_ground(&parts, None).is_empty());
    }

    #[test]
    fn a_hidden_actor_keeps_its_presence_copies_when_something_can_show_it() {
        use mir::RefReason as R;
        let set = |r: &[R]| r.iter().copied().collect::<BTreeSet<R>>();
        // Shown: copies whatever names it.
        assert!(copies_allowed(false, None));
        // Written hidden: copies when a script, a quest target, a linked
        // reference or an enable group can show it later.
        for reason in [
            R::Script,
            R::QuestTarget,
            R::LinkedRef,
            R::EnableParent,
            R::EnableChild,
        ] {
            assert!(copies_allowed(true, Some(&set(&[reason]))), "{reason:?}");
        }
        // Nothing that could show it: no copies (it never appears).
        assert!(!copies_allowed(true, None));
        assert!(!copies_allowed(
            true,
            Some(&set(&[R::Condition, R::PackageTarget]))
        ));
    }

    #[test]
    fn a_script_says_whose_open_state_it_reads() {
        assert_eq!(
            open_state_reads(
                "scn A\nif ( PPBulkhead02Ref.GetOpenState == 1 )\n\
                 if getOpenState >= 3 || myLink.getopenstate==1\n\
                 ; X.GetOpenState\nset Y.SetOpenState to 1\n"
            ),
            ["ppbulkhead02ref", "", "mylink"]
        );
    }

    #[test]
    fn a_script_without_a_trigger_block_holds_code() {
        assert!(script_holder(
            "scn A\nshort x\nbegin GameMode\n set x to 1\nend\n"
        ));
        assert!(script_holder(
            "scn A\n  BEGIN onLoad ; a comment\nend\nbegin OnActivate\nend"
        ));
        assert!(!script_holder("scn A\nbegin OnTriggerEnter player\nend\n"));
        assert!(!script_holder(
            "scn A\nbegin GameMode\nend\nbegin onTrigger\nend\n"
        ));
        assert!(!script_holder("scn A\n; begin GameMode\nshort x\n"));
    }

    /// Two levels: ground (z 0..100) and a deck (z 1000..1100) whose
    /// surface lies near every point above z 900; nothing stood on the deck
    /// before (`previous` 0) except at x >= 500.
    struct TwoDecks {
        levels: Vec<map_builder::levels::LevelSummary>,
    }

    impl LevelLookup for TwoDecks {
        fn near_surface(&self, p: [f32; 3]) -> Option<u8> {
            if p[0] < 0.0 {
                return None;
            }
            Some(u8::from(p[2] > 900.0))
        }

        fn previous(&self, p: [f32; 3], _teleport: bool) -> u8 {
            u8::from(p[2] > 900.0 && p[0] >= 500.0)
        }

        /// The ground under everything; the deck under x >= 500 and under
        /// x <= -500 (a deck with no surface near, the test's way).
        fn over(&self, p: [f32; 3]) -> Option<u8> {
            if p[2] < 0.0 {
                return None;
            }
            Some(u8::from(p[2] >= 1000.0 && p[0].abs() >= 500.0))
        }

        fn summaries(&self) -> &[map_builder::levels::LevelSummary] {
            &self.levels
        }
    }

    fn two_decks() -> TwoDecks {
        let summary = |level: u8, z: [f32; 2]| map_builder::levels::LevelSummary {
            level,
            z_range: z,
            ..Default::default()
        };
        TwoDecks {
            levels: vec![summary(0, [0.0, 100.0]), summary(1, [1000.0, 1100.0])],
        }
    }

    /// Nobody is put down behind a door that is locked on either side, hidden
    /// at the start or has a script (contracts 14.138).
    #[test]
    fn a_shut_door_is_not_passed_by() {
        let door = placed(1, "DOOR", [0.0; 3]);
        assert_eq!(passed_by(&door, Some(&door), false), None);
        assert_eq!(passed_by(&door, None, false), None);
        assert_eq!(
            passed_by(&door, None, true),
            Some("has a script of its own")
        );
        let mut locked = door.clone();
        locked.lock = Some(mir::LockDoc {
            level: 25,
            key: None,
            flags: 0,
        });
        assert_eq!(passed_by(&locked, None, false), Some("is locked"));
        assert_eq!(passed_by(&door, Some(&locked), false), Some("is locked"));
        let mut hidden = door.clone();
        hidden.flags.initially_disabled = true;
        let why = passed_by(&hidden, None, false);
        assert_eq!(why, Some("is hidden at the start"));
    }

    fn placed(id: u32, kind: &str, position: [f32; 3]) -> mir::Reference {
        let key = |local_id| mir::FormKey {
            plugin: "test.esm".to_owned(),
            local_id,
        };
        mir::Reference {
            form: key(id),
            editor_id: None,
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Persistent,
            base: key(id + 0x100),
            base_kind: Some(kind.to_owned()),
            base_editor_id: None,
            model: Some("x.nif".to_owned()),
            mesh: None,
            transform: mir::Transform {
                position,
                rotation: [0.0; 3],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            owner: None,
            trigger_volume: false,
            armed: None,
            primitive: None,
        }
    }

    #[test]
    fn a_usable_object_outside_the_height_bands_stands_on_one_elevation_only() {
        use crate::handdown::{Home, Surface, home, rise};
        // Two storeys, sliced at 0 and at 600; the upper one has a landing
        // at 900, walked with it. A terminal hangs 100 over the landing; the
        // upper elevation's pruning took it out of its references.
        let cuts = [0.0, 600.0].map(map_slicer::InteriorSlice::at);
        let span = |r: &mir::Reference| {
            let z = r.transform.position[2];
            [z - 5.0, z + 40.0]
        };
        let terminal = placed(0x30, "TERM", [50.0, 50.0, 1005.0]);
        let mut lists = [
            vec![placed(0x31, "CONT", [0.0; 3]), terminal.clone()],
            vec![],
        ];
        let floor = |z: f32, elevation| Surface {
            corners: [[0.0, 0.0, z], [200.0, 0.0, z], [0.0, 200.0, z]],
            elevation: Some(elevation),
        };
        let floors = [floor(0.0, 0), floor(600.0, 1), floor(900.0, 1)];
        let on = |lists: &[Vec<mir::Reference>; 2]| -> Vec<usize> {
            (0..2)
                .filter(|e| {
                    lists[*e]
                        .iter()
                        .any(|r| r.form == terminal.form && !cut_skips(&cuts[*e], span(r)))
                })
                .collect()
        };
        assert!(on(&lists).is_empty());
        let z = span(&terminal);
        let Home::On { elevation, floor_z } = home(&floors, [50.0, 50.0], z) else {
            panic!("no floor");
        };
        assert_eq!((elevation, floor_z), (1, 900.0));
        let mut moved = terminal.clone();
        let cut = &cuts[elevation];
        moved.transform.position[2] += cut.floor_z + rise(cut, z, floor_z) - z[0];
        // Handed over twice, it is still there once.
        hand_over(&mut lists[elevation], moved.clone());
        hand_over(&mut lists[elevation], moved);
        assert_eq!(on(&lists), [1]);
        assert_eq!(lists[1].len(), 1);
        assert_eq!(lists[1][0].transform.position, [50.0, 50.0, 705.0]);
        // The lower elevation's copy is the source's, and its cut skips it.
        assert_eq!(lists[0][1], terminal);
    }

    #[test]
    fn a_door_whose_mesh_the_height_cut_skips_is_handed_over_with_its_mesh_on_the_floor() {
        let teleport = |r: &mut mir::Reference| {
            r.teleport = Some(mir::TeleportDoc {
                door: r.base.clone(),
                cell: None,
                position: [0.0; 3],
                rotation: [0.0; 3],
            });
        };
        // Floor at 1000, cut 210 above it, hanging from 160 up.
        let cut = map_slicer::InteriorSlice::at(1000.0);
        // An invisible load door: origin 200 above the floor (in the band),
        // its effect mesh from 20 to 300 above its origin (above the cut).
        let mut floating = placed(0x20, "DOOR", [0.0, 0.0, 1200.0]);
        // An ordinary door: origin on the floor, mesh 0 to 220 above it.
        let mut ordinary = placed(0x21, "DOOR", [100.0, 0.0, 1000.0]);
        // A door on a joined landing above the cut: by its origin, as before.
        let mut landing = placed(0x22, "DOOR", [200.0, 0.0, 1300.0]);
        // A container whose mesh hangs: not a door, left as it is.
        let hanging = placed(0x23, "CONT", [300.0, 0.0, 1200.0]);
        for r in [&mut floating, &mut ordinary, &mut landing] {
            teleport(r);
        }
        let mut references = vec![floating, ordinary, landing, hanging];
        let doors: BTreeSet<String> = references.iter().map(|r| r.form.to_string()).collect();
        let bounds = |r: &mir::Reference| {
            let z = r.transform.position[2];
            Some(match r.form.local_id {
                0x20 => [z + 20.0, z + 300.0],
                0x23 => [z + 10.0, z + 100.0],
                _ => [z, z + 220.0],
            })
        };
        assert!(cut_skips(&cut, [1220.0, 1500.0]));
        assert!(!cut_skips(&cut, [1000.0, 1220.0]));
        let got = doors_onto_floor(&mut references, &doors, &cut, bounds);
        assert_eq!(got, (1, 1));
        let z: Vec<f32> = references.iter().map(|r| r.transform.position[2]).collect();
        // The floating door's mesh now starts on the floor (origin 20 under it).
        assert_eq!(z, vec![980.0, 1000.0, 1000.0, 1200.0]);
        let [lo, hi] = bounds(&references[0]).unwrap();
        assert!(!cut_skips(&cut, [lo, hi]));
        // Without mesh bounds only the origin rule applies.
        let mut again = vec![placed(0x24, "DOOR", [0.0, 0.0, 1200.0])];
        teleport(&mut again[0]);
        let doors: BTreeSet<String> = [again[0].form.to_string()].into();
        assert_eq!(doors_onto_floor(&mut again, &doors, &cut, |_| None), (0, 0));
        assert_eq!(again[0].transform.position[2], 1200.0);
    }

    #[test]
    fn a_deck_no_transition_or_door_reaches_leaves_its_objects_on_a_linked_level() {
        let split = two_decks();
        let chest = placed(0x40, "CONT", [10.0, 0.0, 1010.0]);
        let item = placed(0x41, "MISC", [20.0, 0.0, 1010.0]);
        let ground = placed(0x42, "CONT", [30.0, 0.0, 10.0]);
        let references = vec![chest, item, ground.clone()];
        let plain: BTreeSet<&str> = ["DOOR", "CONT", "MISC"].into_iter().collect();
        let none = BTreeSet::new();
        let markers: BTreeSet<u8> = [0, 1].into();
        let assign = |references: &[mir::Reference], linked: &BTreeSet<u8>| {
            assign_gameplay_levels(
                &split,
                references,
                |r, key| is_level_gameplay_ref(r, key, &plain, &none, &none, &none),
                |_| &markers,
                linked,
                120.0,
            )
        };
        // No transition joins the deck to the ground: both go to the ground.
        let got = assign(&references, &BTreeSet::from([0]));
        assert_eq!(got.levels["test.esm:000040"], 0);
        assert_eq!(got.levels["test.esm:000041"], 0);
        assert_eq!(got.levels["test.esm:000042"], 0);
        assert_eq!(got.off_ground, 0);
        assert!(got.lines.is_empty(), "{:?}", got.lines);
        // A teleport door on the deck: a walker arrives there through it.
        let mut door = placed(0x43, "DOOR", [40.0, 0.0, 1010.0]);
        door.teleport = Some(mir::TeleportDoc {
            door: ground.form.clone(),
            cell: None,
            position: [0.0; 3],
            rotation: [0.0; 3],
        });
        let mut with_door = references.clone();
        with_door.push(door);
        let got = assign(&with_door, &BTreeSet::from([0]));
        assert_eq!(got.levels["test.esm:000040"], 1);
        assert_eq!(got.levels["test.esm:000043"], 1);
        // An entrance on the deck with the ground unlinked: the ground's
        // objects go up to the deck.
        let got = assign(&references, &BTreeSet::from([1]));
        assert_eq!(got.levels["test.esm:000040"], 1);
        assert_eq!(got.levels["test.esm:000042"], 1);
        assert!(
            got.lines.contains(
                &"level assignment: test.esm:000042 placed on level 1 (unlinked level 0, \
                  near-surface there; z=10; CONT; before on level 0)"
                    .to_owned()
            ),
            "{:?}",
            got.lines
        );
    }

    #[test]
    fn an_object_high_over_an_upper_deck_with_no_surface_near_takes_the_deck() {
        let split = two_decks();
        // At z 1,600 over the deck (x <= -500), far from every surface: no
        // level's height range holds it within the clearance, so the rule of
        // the markers' levels alone would leave it on level 0.
        let high = placed(0x30, "CONT", [-600.0, 0.0, 1600.0]);
        // Wall-mounted beside the deck, only the ground under it: as before.
        let mounted = placed(0x31, "CONT", [-10.0, 0.0, 1150.0]);
        // Over the deck, but its cell's markers are on the ground only.
        let markers_below = placed(0x32, "CONT", [-700.0, 0.0, 1600.0]);
        let references = vec![high, mounted, markers_below];
        let plain: BTreeSet<&str> = ["CONT"].into_iter().collect();
        let none = BTreeSet::new();
        let both: BTreeSet<u8> = [0, 1].into();
        let ground: BTreeSet<u8> = [0].into();
        let got = assign_gameplay_levels(
            &split,
            &references,
            |r, key| is_level_gameplay_ref(r, key, &plain, &none, &none, &none),
            |r| {
                if r.form.local_id == 0x32 {
                    &ground
                } else {
                    &both
                }
            },
            &BTreeSet::from([0, 1]),
            120.0,
        );
        assert_eq!(got.levels["test.esm:000030"], 1);
        assert_eq!(got.levels["test.esm:000031"], 1);
        assert_eq!(got.levels["test.esm:000032"], 0);
        assert_eq!(
            got.lines,
            [
                "level assignment: test.esm:000030 placed on level 1 (over-deck; z=1600; CONT; \
                 before on level 0)",
                "level assignment: test.esm:000031 placed on level 1 (marker-connected; \
                 z=1150; CONT; before on level 0)",
            ]
        );
    }

    #[test]
    fn only_usable_activators_leave_level_zero_for_an_upper_level() {
        let split = two_decks();
        let decorative = placed(0x10, "ACTI", [10.0, 0.0, 1010.0]);
        let scripted = placed(0x11, "ACTI", [20.0, 0.0, 1010.0]);
        let terminal = placed(0x12, "TERM", [30.0, 0.0, 1010.0]);
        let chair = placed(0x13, "FURN", [40.0, 0.0, 1010.0]);
        let ground_terminal = placed(0x14, "TERM", [50.0, 0.0, 10.0]);
        // Wall-mounted beside the deck, no surface near: its cell's markers.
        let mounted = placed(0x15, "TERM", [-10.0, 0.0, 1150.0]);
        // Already on the deck before: now off level 0 only.
        let deck_terminal = placed(0x16, "TERM", [600.0, 0.0, 1010.0]);
        let references = vec![
            decorative,
            scripted.clone(),
            terminal,
            chair,
            ground_terminal,
            mounted,
            deck_terminal,
        ];
        let plain: BTreeSet<&str> = ["DOOR", "CONT", "MISC"].into_iter().collect();
        let usable: BTreeSet<String> = [scripted.form.to_string()].into();
        let none = BTreeSet::new();
        let markers: BTreeSet<u8> = [0, 1].into();
        let got = assign_gameplay_levels(
            &split,
            &references,
            |r, key| is_level_gameplay_ref(r, key, &plain, &none, &none, &usable),
            |_| &markers,
            &BTreeSet::from([0, 1]),
            120.0,
        );
        // Decorative activator and furniture are scenery: unchanged.
        assert!(!got.levels.contains_key("test.esm:000010"));
        assert!(!got.levels.contains_key("test.esm:000013"));
        assert_eq!(got.levels["test.esm:000011"], 1);
        assert_eq!(got.levels["test.esm:000012"], 1);
        assert_eq!(got.levels["test.esm:000014"], 0);
        assert_eq!(got.levels["test.esm:000015"], 1);
        assert_eq!(got.levels["test.esm:000016"], 1);
        assert_eq!(got.off_ground, 4);
        assert_eq!(
            got.lines,
            [
                "level assignment: test.esm:000011 placed on level 1 (near-surface; z=1010; \
                 ACTI; before on level 0)",
                "level assignment: test.esm:000012 placed on level 1 (near-surface; z=1010; \
                 TERM; before on level 0)",
                "level assignment: test.esm:000015 placed on level 1 (marker-connected; \
                 z=1150; TERM; before on level 0)",
                "level assignment: test.esm:000016 placed on level 1 (near-surface; z=1010; \
                 TERM; before on levels 0 and 1)",
            ]
        );
        // Markers of its cell on level 0 only: the mounted terminal stays.
        let ground_only: BTreeSet<u8> = [0].into();
        let got = assign_gameplay_levels(
            &split,
            &references[5..6],
            |r, key| is_level_gameplay_ref(r, key, &plain, &none, &none, &usable),
            |_| &ground_only,
            &BTreeSet::from([0, 1]),
            120.0,
        );
        assert_eq!(got.levels["test.esm:000015"], 0);
        assert!(got.lines.is_empty());
    }

    #[test]
    fn markers_count_by_their_own_cell_else_the_window() {
        let cell = |id: u32, references: Vec<mir::Reference>| CellDoc {
            schema_version: 1,
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: id,
            },
            editor_id: None,
            name: None,
            location: CellLocation::Interior,
            flags: 0,
            water_height: None,
            land: None,
            references,
            navmeshes: Vec::new(),
        };
        let mut upper_marker = placed(0x20, "STAT", [0.0, 0.0, 1010.0]);
        upper_marker.model = None;
        let object = placed(0x21, "TERM", [0.0, 0.0, 1150.0]);
        let elsewhere = placed(0x22, "TERM", [0.0, 0.0, 1150.0]);
        let cells = vec![
            cell(1, vec![upper_marker, object.clone()]),
            cell(2, vec![elsewhere.clone()]),
        ];
        let connected: BTreeSet<u8> = [0, 1].into();
        let markers = MarkerLevels::of(&cells, &connected, |p| Some(u8::from(p[2] > 900.0)));
        assert_eq!(markers.near(&object.form), &BTreeSet::from([1]));
        // A cell without markers: the window's.
        assert_eq!(markers.near(&elsewhere.form), &BTreeSet::from([1]));
        // Only levels joined to the entrance's count.
        let markers = MarkerLevels::of(&cells, &BTreeSet::from([0]), |p| {
            Some(u8::from(p[2] > 900.0))
        });
        assert_eq!(markers.near(&object.form), &BTreeSet::from([0]));
    }

    #[test]
    fn a_trigger_picks_the_walkable_storey_holding_its_height_not_elevation_zero() {
        // Three storeys (7744, 8000, 8256, cut 210 above each). A tall trigger
        // centered at z=8134.5 (above InteriorBuild's +100 band, inside e1's
        // slice cut) where only e1 is walkable under it must land on e1.
        let bands = [
            TriggerBand {
                elevation: 0,
                span: Some([7704.0, 7954.0]),
                floor_z: Some(7744.0),
                holds_ref: false,
                walkable_in_radius: false,
                walkable_at_center: false,
                stood_in: 0,
                ground_in: 0,
            },
            TriggerBand {
                elevation: 1,
                span: Some([7960.0, 8210.0]),
                floor_z: Some(8000.0),
                holds_ref: false,
                walkable_in_radius: true,
                walkable_at_center: true,
                stood_in: 0,
                ground_in: 0,
            },
            TriggerBand {
                elevation: 2,
                span: Some([8216.0, 8466.0]),
                floor_z: Some(8256.0),
                holds_ref: false,
                walkable_in_radius: false,
                walkable_at_center: false,
                stood_in: 0,
                ground_in: 0,
            },
        ];
        assert_eq!(pick_trigger_elevation(&bands, 8134.5, 64.0), 1);

        // When two stacked storeys are both walkable, the vertical span picks
        // the matching storey.
        let stacked = [
            TriggerBand {
                elevation: 0,
                span: Some([-40.0, 210.0]),
                floor_z: Some(0.0),
                holds_ref: false,
                walkable_in_radius: true,
                walkable_at_center: true,
                stood_in: 0,
                ground_in: 0,
            },
            TriggerBand {
                elevation: 1,
                span: Some([216.0, 466.0]),
                floor_z: Some(256.0),
                holds_ref: false,
                walkable_in_radius: true,
                walkable_at_center: true,
                stood_in: 0,
                ground_in: 0,
            },
        ];
        assert_eq!(pick_trigger_elevation(&stacked, 60.0, 40.0), 0);
        assert_eq!(pick_trigger_elevation(&stacked, 320.0, 40.0), 1);
    }

    #[test]
    fn a_trigger_lies_where_people_stand_in_it_though_the_ground_has_no_span() {
        // The ground of an outdoor map has no span of its own; a roof whose
        // band reaches down to the box has one, and a walkable hex near it.
        let band = |elevation, span, at_center, stood_in| TriggerBand {
            elevation,
            span,
            floor_z: None,
            holds_ref: false,
            walkable_in_radius: true,
            walkable_at_center: at_center,
            stood_in,
            ground_in: stood_in,
        };
        let roof = Some([6960.0, 7300.0]);
        let bands = [band(0, None, true, 90), band(1, roof, false, 0)];
        assert_eq!(pick_trigger_elevation(&bands, 7120.0, 128.0), 0);
        // Over both storeys: the one with more room in it.
        let bands = [band(0, None, true, 12), band(1, roof, true, 90)];
        assert_eq!(pick_trigger_elevation(&bands, 7120.0, 128.0), 1);
        // In a shut doorway nobody stands: the storey whose floor it is on.
        let mut doorway = [band(0, None, false, 0), band(1, roof, true, 0)];
        assert_eq!(pick_trigger_elevation(&doorway, 7120.0, 128.0), 1);
        doorway[0].ground_in = 3;
        assert_eq!(pick_trigger_elevation(&doorway, 7120.0, 128.0), 0);
        // A tall one with the floors of two storeys in it stands on the lower,
        // though its centre is nearer the upper.
        let mut tall = [band(0, None, false, 0), band(1, None, false, 0)];
        (tall[0].ground_in, tall[0].floor_z) = (5, Some(5952.0));
        (tall[1].ground_in, tall[1].floor_z) = (5, Some(6208.0));
        assert_eq!(pick_trigger_elevation(&tall, 6093.0, 150.0), 0);
    }

    #[test]
    fn script_actor_moves_extracts_moveto_and_addscriptpackage() {
        let src = "scn Test\n\
            begin GameMode\n\
                ; GuardRef.MoveTo CommentMarker\n\
                OfficerRef.MoveTo CellHallMarker\n\
                OfficerRef.AddScriptPackage PatrolHallPkg\n\
                if OfficerRef.GetDead == 0\n\
                endif\n\
            end\n";
        assert_eq!(
            script_actor_moves(src),
            vec![
                (
                    "officerref".to_owned(),
                    ScriptMove::MoveTo("cellhallmarker".to_owned())
                ),
                (
                    "officerref".to_owned(),
                    ScriptMove::AddPackage("patrolhallpkg".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn a_package_without_a_place_is_about_its_target() {
        let form = |id| mir::FormKey::new("a.esm", id);
        let place = |location_type, form| mir::PackageLocationRow {
            location_type,
            form,
            value: 0,
            radius: 0,
        };
        let target = |target_type| mir::PackageTargetRow {
            target_type,
            form: Some(form(7)),
            value: 7,
            count: 0,
        };
        let row = |location, target| mir::PackageRow {
            form: form(1),
            editor_id: None,
            package_type: Some(15),
            type_name: None,
            flags: None,
            schedule: None,
            location,
            location2: None,
            target,
            target2: None,
            dialogue_topic: None,
            combat_style: None,
            conditions: Vec::new(),
            scripts: Vec::new(),
            pkdt_size: None,
            behaviour_flags: None,
            behaviour_flags_raw: None,
            type_flags: None,
            patrol_repeats: None,
            events: Vec::new(),
        };
        let person = Some(target(0));
        assert_eq!(target_alone(&row(None, person.clone())), Some(&form(7)));
        // "Near where he stands" names no place.
        let near = Some(place(2, None));
        assert_eq!(target_alone(&row(near, person.clone())), Some(&form(7)));
        // A place of its own, its home or the linked one goes before the
        // target.
        let home = Some(place(3, None));
        assert_eq!(target_alone(&row(home, person.clone())), None);
        let own = Some(place(0, Some(form(9))));
        assert_eq!(target_alone(&row(own, person.clone())), None);
        assert_eq!(target_alone(&row(Some(place(6, None)), person)), None);
        // A kind of object is nobody in particular.
        assert_eq!(target_alone(&row(None, Some(target(1)))), None);
        assert_eq!(target_alone(&row(None, None)), None);
    }

    #[test]
    fn who_a_script_moves_does_not_stay() {
        let sources = [
            "CassRef.MoveTo player".to_owned(),
            "; KeithRef.MoveTo Cell\nParkerRef.AddScriptPackage Arrest".to_owned(),
        ];
        let moved = moved_by_name(&sources);
        assert_eq!(moved.into_iter().collect::<Vec<_>>(), ["cassref"]);
    }

    /// A split of `floors` (height, area), joined by connectors between
    /// the pairs of floor indices `joins`.
    fn split_of(
        floors: &[(f32, f32)],
        joins: &[(usize, usize)],
    ) -> map_builder::storeys::StoreySplit {
        let floor = |(z, area): (f32, f32)| map_builder::storeys::Floor {
            floor_z: z,
            z_range: [z, z],
            area,
            triangles: 1,
            min: [0.0; 2],
            max: [1.0; 2],
            centre: [0.0; 2],
            members: Vec::new(),
        };
        map_builder::storeys::StoreySplit {
            floors: floors.iter().copied().map(floor).collect(),
            connectors: joins
                .iter()
                .map(|(a, b)| map_builder::storeys::Connector {
                    triangles: 2,
                    z_range: [floors[*a].0, floors[*b].0],
                    landings: vec![
                        map_builder::storeys::StoreyLanding {
                            floor: *a,
                            point: [0.0, 0.0, floors[*a].0],
                        },
                        map_builder::storeys::StoreyLanding {
                            floor: *b,
                            point: [0.0, 0.0, floors[*b].0],
                        },
                    ],
                })
                .collect(),
            triangles: 0,
            floor_triangles: 0,
            connector_triangles: 0,
            neighbours: true,
        }
    }

    fn storeys_of(split: &map_builder::storeys::StoreySplit) -> Vec<Storey> {
        group_floors(split, &map_builder::storeys::SplitOptions::default())
    }

    #[test]
    fn a_landing_joins_the_floor_it_leads_to_and_the_door_follows() {
        // A basement (z 0, 400 hexes of 70 units) and a stair head by the
        // door (z 250, two hexes): one storey, the door's.
        let hex = 70.0f32 * 70.0;
        let split = split_of(&[(0.0, 400.0 * hex), (250.0, 2.0 * hex)], &[(0, 1)]);
        let mut storeys = storeys_of(&split);
        assert_eq!(storeys.len(), 2);
        let rule = world_storeys(
            &split,
            &mut storeys,
            &[("door".into(), [0.5, 0.5, 255.0])],
            14_000.0,
        );
        assert_eq!(storeys.len(), 1, "{:?}", rule.lines);
        assert_eq!(storeys[0].floors, [0, 1]);
        assert_eq!(rule.chosen, [0]);
        assert_eq!(rule.door_storeys["door"], 0);
        assert!(rule.lines.iter().any(|l| l.starts_with("landing joined")));
    }

    #[test]
    fn kept_storeys_joined_only_through_left_out_ones_get_a_stair_across() {
        // Six floors 256 apart in one stair hall (0-1-2-3-4-5); kept: 0, 2
        // and 5 (as elevations 0, 1, 2), no connector joins two of them.
        let hex = 70.0f32 * 70.0;
        let split = split_of(
            &[
                (0.0, 300.0 * hex),
                (256.0, 300.0 * hex),
                (512.0, 900.0 * hex),
                (768.0, 600.0 * hex),
                (1024.0, 300.0 * hex),
                (1280.0, 300.0 * hex),
            ],
            &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)],
        );
        let storeys = storeys_of(&split);
        assert_eq!(storeys.len(), 6);
        let chosen = [0, 2, 5];
        let bridges = bridge_storeys(&split, &storeys, &chosen, &BTreeMap::new(), &[]);
        let pairs: Vec<(usize, usize)> = bridges.iter().map(|(a, b, _)| (a.0, b.0)).collect();
        assert_eq!(pairs, [(0, 1), (1, 2)], "{bridges:?}");
        // Each stair leaves from the kept storey's own landing.
        assert_eq!(bridges[0].0.1[2], 0.0);
        assert_eq!(bridges[0].1.1[2], 512.0);
        assert_eq!(bridges[1].1.1[2], 1280.0);
        assert!(
            bridges[1].2.contains("z 768.0, z 1024.0"),
            "{}",
            bridges[1].2
        );
        // Joined directly already: nothing to add.
        let direct: BTreeMap<(usize, usize), usize> = [((0, 1), 1), ((1, 2), 1)].into();
        assert!(bridge_storeys(&split, &storeys, &chosen, &direct, &[]).is_empty());
    }

    #[test]
    fn a_door_belongs_to_the_floor_under_it_not_only_the_nearest_in_height() {
        // A hall (z 0) under the door and a gallery (z 160) far off in
        // plan; the door's origin stands 96 above the hall, nearer the
        // gallery's height.
        let hex = 70.0f32 * 70.0;
        let mut split = split_of(&[(0.0, 900.0 * hex), (160.0, 300.0 * hex)], &[]);
        split.floors[0].min = [0.0, 0.0];
        split.floors[0].max = [1000.0, 1000.0];
        split.floors[1].min = [5000.0, 5000.0];
        split.floors[1].max = [6000.0, 6000.0];
        let mut storeys = storeys_of(&split);
        assert_eq!(storeys.len(), 2);
        let doors = [
            ("front".to_owned(), [500.0, 500.0, 96.0]),
            ("high".to_owned(), [500.0, 500.0, 900.0]),
        ];
        let rule = world_storeys(&split, &mut storeys, &doors, 14_000.0);
        let hall = storeys.iter().position(|s| s.floor_z == 0.0).unwrap();
        let gallery = storeys.iter().position(|s| s.floor_z == 160.0).unwrap();
        assert_eq!(rule.door_storeys["front"], hall, "{:?}", rule.lines);
        // A door far above every floor: the nearest in height.
        assert_eq!(rule.door_storeys["high"], gallery);
    }

    #[test]
    fn storeys_holding_doors_are_kept_before_larger_ones() {
        // Five floors 300 units apart, the two with doors the smallest
        // real floors: they are kept with the largest.
        let hex = 70.0f32 * 70.0;
        let split = split_of(
            &[
                (0.0, 900.0 * hex),
                (300.0, 1000.0 * hex),
                (600.0, 200.0 * hex),
                (900.0, 800.0 * hex),
                (1200.0, 100.0 * hex),
            ],
            &[(0, 1), (1, 2), (2, 3), (3, 4)],
        );
        let mut storeys = storeys_of(&split);
        let doors = [
            ("a".to_owned(), [0.5, 0.5, 610.0]),
            ("b".to_owned(), [0.5, 0.5, 1190.0]),
        ];
        let rule = world_storeys(&split, &mut storeys, &doors, 14_000.0);
        assert_eq!(storeys.len(), 5);
        assert_eq!(rule.chosen, [1, 2, 4]);
        assert_eq!((rule.door_storeys["a"], rule.door_storeys["b"]), (2, 4));
        // Without doors: the three largest, as the rule of other layers.
        let mut storeys = storeys_of(&split);
        let plain = world_storeys(&split, &mut storeys, &[], 14_000.0);
        assert_eq!(plain.chosen, [0, 1, 3]);
    }

    #[test]
    fn shares_follow_the_demand_and_sum_to_the_total() {
        assert_eq!(shares(10, &[1, 1]), [5, 5]);
        assert_eq!(shares(10, &[3, 1]), [8, 2]);
        assert_eq!(shares(7, &[1, 1, 1]), [3, 2, 2]);
        assert_eq!(shares(4096, &[100]), [4096]);
        assert_eq!(shares(5, &[0, 0]), [3, 2]);
        let s = shares(4096, &[3861, 177, 900, 450]);
        assert_eq!(s.iter().sum::<usize>(), 4096);
        assert!(s[0] > s[2] && s[2] > s[3] && s[3] > s[1]);
    }

    #[test]
    fn automatic_stems_drop_the_worldspace_and_stay_distinct() {
        let mut taken = BTreeSet::new();
        let a = auto_stem("MegatonMoriartysSaloon", "MegatonWorld", &taken);
        assert_eq!(a, "moriarty");
        taken.insert(a);
        let b = auto_stem("MegatonClinic", "MegatonWorld", &taken);
        assert_eq!(b, "clinic");
        taken.insert(b);
        let c = auto_stem("MegatonClinic", "MegatonWorld", &taken);
        assert_eq!(c, "clinic02");
        assert_eq!(
            auto_stem("SuperDuperMart", "Wasteland", &BTreeSet::new()),
            "superdup"
        );
    }

    const EXTERIOR: &str = "name = \"town\"\nworldspace = \"TestWorld\"\nplugins = [\"Test.esm\"]\n\
                            x = [-1, 1]\ny = [-1, 1]\nmap_center = [0.0, 0.0]\nloot = true\n";

    fn dir_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        dir
    }

    #[test]
    fn target_b_keys_are_laid_under_every_map_and_left_out_of_the_layer_key() {
        use crate::target_b::{Cuts, RenderTarget};
        let dir = dir_with(&[("town.toml", EXTERIOR)]);
        let plain = "name = \"town-layer\"\n\n\
                     [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n\n\
                     [[maps]]\nslice = \"town.toml\"\nmap = \"other\"\n";
        let base = LayerSpec::from_toml(plain, dir.path()).unwrap();
        // The top level, `[all_maps.backdrop]` and a `[[maps]]` entry, in
        // that order of precedence; districts on one map.
        let text = "name = \"town-layer\"\nrender_target = \"backdrop\"\n\n\
                    [backdrop]\nchunk_size = 128\nfade_kerb_z = 40\n\n\
                    [all_maps.backdrop]\nfade_kerb_z = 50\n\n\
                    [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n\
                    split = \"auto:2\"\ndistrict_margin_hexes = 5\n\n\
                    [[maps.districts]]\nmap = \"town\"\n\n\
                    [[maps.districts]]\nmap = \"town2\"\nentrance = [10, 20]\n\n\
                    [[maps]]\nslice = \"town.toml\"\nmap = \"other\"\n\
                    render_target = \"tiles\"\n";
        let layer = LayerSpec::from_toml(text, dir.path()).unwrap();
        let (town, other) = (&layer.maps[0].slice, &layer.maps[1].slice);
        assert_eq!(town.render_target, Some(RenderTarget::Backdrop));
        assert_eq!(other.render_target, Some(RenderTarget::Tiles));
        let table = town.backdrop.as_ref().unwrap();
        assert_eq!(
            (table.chunk_size, table.fade_kerb_z),
            (Some(128), Some(50.0))
        );
        let districts = crate::target_b::Districts::from_slice(town)
            .unwrap()
            .unwrap();
        assert_eq!(districts.cuts, Cuts::Auto(2));
        assert_eq!(districts.margin_hexes, 5);
        assert_eq!(districts.districts[1].entrance, Some([10.0, 20.0]));
        assert!(other.districts.is_none());
        // The table and the target line are not part of the layer's key
        // text: the effective values are in each map's own key.
        let lines_only = "name = \"town-layer\"\nrender_target = \"tiles\"\n\n\
                          [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n\n\
                          [[maps]]\nslice = \"town.toml\"\nmap = \"other\"\nrender_target = \"tiles\"\n";
        assert_eq!(
            LayerSpec::from_toml(lines_only, dir.path()).unwrap().source,
            base.source
        );
        assert!(layer.source.contains("[[maps.districts]]"));
        assert!(!layer.source.contains("chunk_size"));
        // A top-level target with no table is a plain backdrop.
        let bare = "name = \"l\"\nrender_target = \"backdrop\"\n\n\
                    [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n";
        let bare = LayerSpec::from_toml(bare, dir.path()).unwrap();
        assert_eq!(
            bare.maps[0].slice.render_target,
            Some(RenderTarget::Backdrop)
        );
        assert!(bare.maps[0].slice.backdrop.is_none());
        // A bad value or an unknown key is refused when the file is read.
        let bad = text.replace("chunk_size = 128", "chunk_size = 100");
        assert!(
            LayerSpec::from_toml(&bad, dir.path())
                .unwrap_err()
                .contains("chunk_size")
        );
        let bad = text.replace("chunk_size = 128", "chunk = 128");
        assert!(LayerSpec::from_toml(&bad, dir.path()).is_err());
        // District stems: unique in the layer, not another map's.
        let clash = text.replace("map = \"town2\"", "map = \"other\"");
        let error = LayerSpec::from_toml(&clash, dir.path()).unwrap_err();
        assert!(error.contains("another map of the layer"), "{error}");
        let twice = format!(
            "{text}\nsplit = \"auto:2\"\n\n[[maps.districts]]\nmap = \"town2\"\n\n\
             [[maps.districts]]\nmap = \"town3\"\n"
        );
        assert!(LayerSpec::from_toml(&twice, dir.path()).is_err());
        let two_parents = text.replace(
            "render_target = \"tiles\"\n",
            "split = \"auto:2\"\n\n[[maps.districts]]\nmap = \"town2\"\n\n\
             [[maps.districts]]\nmap = \"q\"\n",
        );
        let error = LayerSpec::from_toml(&two_parents, dir.path()).unwrap_err();
        assert!(error.contains("listed twice"), "{error}");
        // An interior made from the exterior does not take its districts.
        let base_table = {
            let mut t = slice_table(town);
            t.insert("name".into(), toml::Value::String("town".into()));
            t
        };
        let interior = interior_table(&base_table, "TownInn");
        for key in ["districts", "split", "district_margin_hexes", "map"] {
            assert!(!interior.contains_key(key), "{key}");
        }
        assert!(interior.contains_key("render_target"));
    }

    #[test]
    fn sim_options_are_read_checked_and_left_out_of_the_map_key() {
        let dir = dir_with(&[("town.toml", EXTERIOR)]);
        let plain = "name = \"town-layer\"\nsim = true\n\n\
                     [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n";
        let with = format!(
            "{plain}\n[sim_options]\n# the town's own faction\n\
             team_factions = [\"TownFaction\"]\nquest_depth = 2\n"
        );
        let layer = LayerSpec::from_toml(&with, dir.path()).unwrap();
        let table = layer.sim_options.clone().expect("the table");
        let config: transpile::ir::SimConfig = toml::Value::Table(table).try_into().unwrap();
        assert_eq!(config.team_factions, ["TownFaction"]);
        assert_eq!(config.quest_depth, 2);
        let without = LayerSpec::from_toml(plain, dir.path()).unwrap();
        assert!(without.sim_options.is_none());
        assert_eq!(
            layer.source, without.source,
            "a simulation option does not change the map stage's key"
        );
        // A table before the maps is cut up to the next header.
        let early = "name = \"town-layer\"\nsim = true\n\n[sim_options]\nquest_depth = 3\n\n\
                     [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\n";
        let layer = LayerSpec::from_toml(early, dir.path()).unwrap();
        assert!(layer.source.contains("[[maps]]") && !layer.source.contains("quest_depth"));
        // Unknown keys and wrong types are refused.
        let bad = format!("{plain}\n[sim_options]\nteam_faction = [\"TownFaction\"]\n");
        let error = LayerSpec::from_toml(&bad, dir.path()).unwrap_err();
        assert!(error.contains("unknown key \"team_faction\""), "{error}");
        let bad = format!("{plain}\n[sim_options]\nteam_factions = \"TownFaction\"\n");
        assert!(LayerSpec::from_toml(&bad, dir.path()).is_err());
        // The optional spacing the defaults leave out is a key too.
        let spaced = format!("{plain}\n[sim_options]\nunits_per_hex = 56.0\n");
        let layer = LayerSpec::from_toml(&spaced, dir.path()).unwrap();
        let config: transpile::ir::SimConfig =
            toml::Value::Table(layer.sim_options.clone().unwrap())
                .try_into()
                .unwrap();
        assert_eq!(config.units_per_hex, Some(56.0));
    }

    #[test]
    fn a_layer_file_resolves_its_maps_with_overrides() {
        let dir = dir_with(&[("town.toml", EXTERIOR)]);
        let text = "name = \"town-layer\"\nstart = \"inn\"\n[all_maps]\nwire = true\n\
                    [[maps]]\nslice = \"town.toml\"\nmap = \"town\"\nlevels = \"auto\"\n\
                    [[maps]]\ninterior = \"TestInn\"\nmap = \"inn\"\ncut_height = 150.0\n";
        let layer = LayerSpec::from_toml(text, dir.path()).unwrap();
        assert_eq!(layer.maps.len(), 2);
        let town = &layer.maps[0].slice;
        assert_eq!(town.map_stem(), "town");
        assert_eq!(town.levels.as_deref(), Some("auto"));
        assert_eq!(town.wire, Some(true));
        let inn = &layer.maps[1].slice;
        assert_eq!(inn.interior.as_deref(), Some("TestInn"));
        assert_eq!(inn.cut_height, Some(150.0));
        assert_eq!(
            inn.storeys.as_deref(),
            Some("auto"),
            "an interior of a layer splits its storeys"
        );
        assert!(inn.place_disabled && inn.map_center.is_none() && inn.levels.is_none());
        assert_eq!(inn.loot, Some(true), "the exterior's keys");
        assert_eq!(inn.wire, Some(true), "and [all_maps]");
        let union = layer.union_slice();
        assert_eq!(union.name, "town-layer");
        assert_eq!(union.loot, Some(true));
        assert!(union.interior.is_none());
    }

    #[test]
    fn bad_layers_are_refused() {
        let dir = dir_with(&[("town.toml", EXTERIOR)]);
        for (text, expect) in [
            (
                "name = \"l\"\n[[maps]]\nslice = \"town.toml\"\n[[maps]]\nslice = \"town.toml\"\n",
                "share the stem",
            ),
            (
                "name = \"l\"\n[[maps]]\ninterior = \"Inn\"\n",
                "exterior map listed before",
            ),
            (
                "name = \"l\"\nstart = \"nowhere\"\n[[maps]]\nslice = \"town.toml\"\n",
                "names no map",
            ),
            (
                "name = \"l\"\n[[maps]]\nslice = \"town.toml\"\nstoreys = \"auto\"\n",
                "interior slice",
            ),
            (
                "name = \"l\"\n[[maps]]\nslice = \"missing.toml\"\n",
                "missing.toml",
            ),
            ("name = \"l\"\n", "at least one"),
        ] {
            let error = LayerSpec::from_toml(text, dir.path()).unwrap_err();
            assert!(error.contains(expect), "{text}: {error}");
        }
    }

    #[test]
    fn whole_world_exteriors_and_districts_clear_readability_clip_checks() {
        assert!(!clear_exterior_clip(false, None));
        assert!(!clear_exterior_clip(false, Some(false)));
        assert!(clear_exterior_clip(true, None));
        assert!(clear_exterior_clip(false, Some(true)));
    }

    #[test]
    fn five_storey_interior_merges_xy_disjoint_island_and_leaves_overlapping_one_out() {
        let floor = |floor_z: f32, min: [f32; 2], max: [f32; 2]| map_builder::storeys::Floor {
            floor_z,
            z_range: [floor_z, floor_z],
            area: (max[0] - min[0]) * (max[1] - min[1]),
            centre: [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5],
            min,
            max,
            triangles: 4,
            members: Vec::new(),
        };
        // Five storeys:
        // - z = 0 (with teleport door), z = 300, z = 600 are the 3 primary elevations (e0, e1, e2).
        // - z = -200 at [-2500, -2100] is XY-disjoint (> 2 hexes clear) -> merges onto e0.
        // - z = 450 at [50, 350] overlaps e0, e1, and e2 in XY -> stays left out.
        let split = map_builder::storeys::StoreySplit {
            floors: vec![
                floor(-200.0, [-2500.0, -2500.0], [-2100.0, -2100.0]),
                floor(0.0, [0.0, 0.0], [400.0, 400.0]),
                floor(300.0, [0.0, 0.0], [500.0, 500.0]),
                floor(450.0, [50.0, 50.0], [350.0, 350.0]),
                floor(600.0, [0.0, 0.0], [600.0, 600.0]),
            ],
            connectors: Vec::new(),
            triangles: 20,
            floor_triangles: 20,
            connector_triangles: 0,
            neighbours: true,
        };
        let mut storeys = storeys_of(&split);
        let doors = [("door0".to_owned(), [200.0, 200.0, 10.0])];
        let rule = world_storeys(&split, &mut storeys, &doors, 14_000.0);
        assert_eq!(storeys.len(), 5);
        assert_eq!(rule.chosen, [1, 2, 4]);
        assert_eq!(rule.merged.len(), 1);
        assert_eq!(rule.merged[0].floor, 0);
        assert_eq!(rule.merged[0].elevation, 0);
        assert_eq!(rule.merged[0].floor_z, -200.0);
        assert!(
            rule.lines
                .iter()
                .any(|l| l.contains("disjoint island merged: floor z -200.0")
                    && l.contains("onto elevation 0")),
            "expected merged report line: {:?}",
            rule.lines
        );
        assert!(
            rule.lines
                .iter()
                .any(|l| l.contains("disjoint island left out: floor z 450.0")),
            "expected overlapping left-out report line: {:?}",
            rule.lines
        );

        // Per-island floor Z on InteriorBuild keeps actors & objects on the
        // merged island in-band without affecting the primary storey.
        let mut build = map_builder::InteriorBuild::new(0.0);
        build.islands.push(map_builder::InteriorIsland {
            min: rule.merged[0].own_min,
            max: rule.merged[0].own_max,
            floor_z: rule.merged[0].floor_z,
        });
        assert_eq!(build.floor_z_at(200.0, 200.0), 0.0);
        assert_eq!(build.floor_z_at(-2300.0, -2300.0), -200.0);
        assert!(build.in_band_at(-2300.0, -2300.0, -197.0));
        assert!(!build.in_band(-197.0));

        // Exact 2-hex (140-unit) XY clearance boundary: 1.5 hexes (105 u) stays
        // left out; 2.5 hexes (175 u) merges cleanly.
        let near_split = map_builder::storeys::StoreySplit {
            floors: vec![
                floor(-200.0, [-505.0, 0.0], [-105.0, 400.0]),
                floor(0.0, [0.0, 0.0], [500.0, 500.0]),
                floor(300.0, [0.0, 0.0], [550.0, 550.0]),
                floor(600.0, [0.0, 0.0], [600.0, 600.0]),
            ],
            connectors: Vec::new(),
            triangles: 16,
            floor_triangles: 16,
            connector_triangles: 0,
            neighbours: true,
        };
        let mut near_storeys = storeys_of(&near_split);
        let near_rule = world_storeys(&near_split, &mut near_storeys, &[], 14_000.0);
        assert!(
            near_rule.merged.is_empty(),
            "island only 1.5 hexes away must stay left out"
        );

        let clear_split = map_builder::storeys::StoreySplit {
            floors: vec![
                floor(-200.0, [-575.0, 0.0], [-175.0, 400.0]),
                floor(0.0, [0.0, 0.0], [500.0, 500.0]),
                floor(300.0, [0.0, 0.0], [550.0, 550.0]),
                floor(600.0, [0.0, 0.0], [600.0, 600.0]),
            ],
            connectors: Vec::new(),
            triangles: 16,
            floor_triangles: 16,
            connector_triangles: 0,
            neighbours: true,
        };
        let mut clear_storeys = storeys_of(&clear_split);
        let clear_rule = world_storeys(&clear_split, &mut clear_storeys, &[], 14_000.0);
        assert_eq!(clear_rule.merged.len(), 1);
        assert_eq!(clear_rule.merged[0].elevation, 0);

        // Conditional interior view-box scale check: compact merged layout fits
        // at 70 units/hex (scale unchanged); wide layout requires > 70 units/hex.
        let cal = foundry_render::Calibration::default();
        let proj = Projection::new(&cal).unwrap();
        let win = MapWindow::from_center([0.0, 0.0], proj.tile_units());
        let compact = crate::view_fit::fit(
            &win,
            &proj,
            &[[-2500.0, -2500.0], [600.0, 600.0]],
            [0.0, 0.0],
            0.0,
            70.0,
        )
        .unwrap();
        assert!(compact.smallest_units_per_hex <= 70.0);
        let wide = crate::view_fit::fit(
            &win,
            &proj,
            &[[-5500.0, -11900.0], [5055.0, 660.0]],
            [0.0, 0.0],
            0.0,
            70.0,
        )
        .unwrap();
        assert!(wide.smallest_units_per_hex > 70.0);
    }

    #[test]
    fn player_move_targets_reads_calls_and_skips_comments_and_other_movers() {
        let source = "setstage X 5\nPlayer.MoveTo StartMarker 0 0 8\n\
                      ; player.moveto Commented\nplayerREF.moveto OtherMark ; note\n\
                      DadREF.moveto DadMark\nif a == 1 player.moveto Third";
        assert_eq!(
            player_move_targets(source),
            ["startmarker", "othermark", "third"]
        );
    }

    #[test]
    fn rescaled_map_nudges_blocked_and_colliding_markers_and_leaves_default_scale_alone() {
        let cal = foundry_render::Calibration::default();
        let proj = Projection::new(&cal).unwrap();
        let win = MapWindow::from_center([0.0, 0.0], proj.tile_units());
        let frame = map_builder::walk::Frame::new(&win, &proj).unwrap();

        let center = 20_100i32;
        let nbrs: Vec<i32> = map_builder::walk::neighbours(center).collect();
        assert_eq!(nbrs.len(), 6);
        let critter_hex = nbrs[0];
        let exit_hex = nbrs[1];
        let free_nbr = nbrs[2];
        let blocked_marker_hex = 20_500i32;
        let blocked_room_hex = map_builder::walk::neighbours(blocked_marker_hex)
            .next()
            .unwrap();

        let mut walk = vec![false; 40_000];
        walk[center as usize] = true;
        walk[critter_hex as usize] = true;
        walk[exit_hex as usize] = true;
        walk[free_nbr as usize] = true;
        walk[blocked_room_hex as usize] = true;

        let make_ref = |form_id: u32, editor_id: &str, hex: i32| {
            let tile = frame.hex_centre_tile(hex).unwrap();
            let [sx, sy] = frame.source_of_tile(tile);
            mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: form_id,
                },
                editor_id: Some(editor_id.to_owned()),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x34,
                },
                base_kind: Some("STAT".to_owned()),
                base_editor_id: Some("MarkerHeading".to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [sx as f32, sy as f32, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: None,
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            }
        };

        let refs = vec![
            make_ref(0x10, "MarkerA", center),
            make_ref(0x11, "MarkerB", center),
            make_ref(0x12, "MarkerBlocked", blocked_marker_hex),
        ];
        let referenced: BTreeSet<String> = refs.iter().map(|r| r.form.to_string()).collect();
        let linked = BTreeSet::new();
        let grouped = BTreeSet::new();
        let objects = vec![map_builder::ObjectRef {
            reference: "test.esm:000099".to_owned(),
            elevation: 0,
            id: 1,
            hex: critter_hex,
            pid: 0x0100_0001,
            hidden: false,
            closes: None,
        }];
        let exits = vec![crate::placements::ExitFact {
            door: "test.esm:000088".to_owned(),
            elevation: 0,
            hex: exit_hex,
            to: "other".to_owned(),
            grids: vec![exit_hex],
        }];
        let base_spots = vec![
            crate::placements::MarkerSpot {
                reference: refs[0].form.to_string(),
                elevation: 0,
                hex: center,
            },
            crate::placements::MarkerSpot {
                reference: refs[1].form.to_string(),
                elevation: 0,
                hex: center,
            },
            crate::placements::MarkerSpot {
                reference: refs[2].form.to_string(),
                elevation: 0,
                hex: blocked_marker_hex,
            },
        ];

        // At default 70 u/hex (and finer 50 u/hex), no marker is ever moved.
        for scale in [70.0, 50.0] {
            let mut spots = base_spots.clone();
            let mut placed_people = vec![BTreeMap::new()];
            let (notes, _) = place_markers_avoiding_cuts(
                scale,
                &mut spots,
                &refs,
                std::slice::from_ref(&walk),
                &objects,
                &exits,
                &frame,
                &referenced,
                &linked,
                &grouped,
                &BTreeSet::new(),
                &[BTreeSet::new()],
                &[BTreeSet::new()],
                &BTreeMap::new(),
                &mut placed_people,
                true,
            );
            assert!(notes.is_empty(), "scale {scale} must not nudge markers");
            assert_eq!(spots, base_spots);
        }

        // At 120 u/hex (> 70), colliding MarkerB skips critter_hex and exit_hex
        // and lands on free_nbr; MarkerBlocked moves 1 step onto blocked_room_hex.
        let mut spots = base_spots;
        let mut placed_people = vec![BTreeMap::new()];
        let (notes, _) = place_markers_avoiding_cuts(
            120.0,
            &mut spots,
            &refs,
            std::slice::from_ref(&walk),
            &objects,
            &exits,
            &frame,
            &referenced,
            &linked,
            &grouped,
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &[BTreeSet::new()],
            &BTreeMap::new(),
            &mut placed_people,
            true,
        );
        assert_eq!(spots[0].hex, center);
        assert_eq!(spots[1].hex, free_nbr);
        assert_eq!(spots[2].hex, blocked_room_hex);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("collides with test.esm:000010"));
        assert!(notes[1].contains("blocked hex, 1 step(s)"));
    }

    #[test]
    fn a_seat_marker_that_cuts_with_a_placed_person_moves_off_the_aisle() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        // Two rooms joined by a 2-hex-wide aisle: (99, 100) and (100, 100).
        let mut walk = vec![false; 40_000];
        for r in 96..=103 {
            for c in 94..=98 {
                walk[r * 200 + c] = true;
            }
            for c in 102..=106 {
                walk[r * 200 + c] = true;
            }
        }
        for r in 99..=100 {
            for c in 99..=101 {
                walk[r * 200 + c] = true;
            }
        }
        let person_hex = 99 * 200 + 100;
        let seat_hex = 100 * 200 + 100;
        let blocked_seat_hex = 101 * 200 + 100;
        let left_need = 100 * 200 + 95;
        let right_need = 100 * 200 + 105;
        let base_needed = vec![BTreeSet::from([left_need, right_need])];

        let make_seat = |form_id: u32, editor_id: &str, hex: i32| -> mir::Reference {
            let tile = frame.hex_centre_tile(hex).unwrap();
            let [sx, sy] = frame.source_of_tile(tile);
            mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: form_id,
                },
                editor_id: Some(editor_id.to_owned()),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x90,
                },
                base_kind: Some("FURN".to_owned()),
                base_editor_id: Some("Chair".to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [sx as f32, sy as f32, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: None,
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            }
        };

        let seat_ref = make_seat(0x50, "BoothSeat", blocked_seat_hex);
        let person_a = "test.esm:000040".to_owned();
        let person_b = "test.esm:000041".to_owned();
        let stay_places = BTreeMap::from([(
            seat_ref.form.to_string(),
            vec![StayClaim {
                person: person_b.clone(),
                hours: None,
            }],
        )]);
        let objects = vec![map_builder::ObjectRef {
            reference: person_a.clone(),
            elevation: 0,
            id: 1,
            hex: person_hex,
            pid: 0x0100_0001,
            hidden: true,
            closes: None,
        }];
        let mut placed_people = vec![BTreeMap::from([(
            person_a.clone(),
            vec![(person_hex, None)],
        )])];
        let mut spots = vec![crate::placements::MarkerSpot {
            reference: seat_ref.form.to_string(),
            elevation: 0,
            hex: seat_hex,
        }];
        let (notes, counts) = place_markers_avoiding_cuts(
            75.0,
            &mut spots,
            std::slice::from_ref(&seat_ref),
            std::slice::from_ref(&walk),
            &objects,
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &stay_places,
            &mut placed_people,
            true,
        );
        assert_eq!(counts.moved, 1, "{notes:?}");
        assert_eq!(counts.kept, 0, "{notes:?}");
        assert_ne!(spots[0].hex, seat_hex);
        assert!(
            !map_builder::cuts_ground(
                &walk,
                &BTreeSet::from([person_hex]),
                &base_needed[0],
                spots[0].hex
            ),
            "moved seat {} still cuts",
            spots[0].hex
        );
        assert!(notes[0].contains("kept walkable ground in one piece"));

        // With allow_default_scale_cuts = false at 70.0 u/hex, a cutting seat
        // is left untouched.
        let mut rescaled_only_spots = vec![crate::placements::MarkerSpot {
            reference: seat_ref.form.to_string(),
            elevation: 0,
            hex: seat_hex,
        }];
        let mut rescaled_only_people = vec![BTreeMap::from([(
            person_a.clone(),
            vec![(person_hex, None)],
        )])];
        let (ro_notes, ro_counts) = place_markers_avoiding_cuts(
            70.0,
            &mut rescaled_only_spots,
            std::slice::from_ref(&seat_ref),
            std::slice::from_ref(&walk),
            &objects,
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &stay_places,
            &mut rescaled_only_people,
            false,
        );
        assert_eq!(rescaled_only_spots[0].hex, seat_hex);
        assert_eq!(ro_counts, map_builder::PlaceCutCounts::default());
        assert!(ro_notes.is_empty());

        // An unreferenced FURN chair (not in person_stay_places) stays put.
        let mut unref_spots = vec![crate::placements::MarkerSpot {
            reference: seat_ref.form.to_string(),
            elevation: 0,
            hex: seat_hex,
        }];
        let mut unref_people = vec![BTreeMap::from([(
            person_a.clone(),
            vec![(person_hex, None)],
        )])];
        let (unref_notes, unref_counts) = place_markers_avoiding_cuts(
            70.0,
            &mut unref_spots,
            std::slice::from_ref(&seat_ref),
            std::slice::from_ref(&walk),
            &objects,
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &BTreeMap::new(),
            &mut unref_people,
            true,
        );
        assert_eq!(unref_spots[0].hex, seat_hex);
        assert_eq!(unref_counts, map_builder::PlaceCutCounts::default());
        assert!(unref_notes.is_empty());

        // Non-cutting seat at default scale stays put with 0 moved, 0 kept.
        let open_hex = 98 * 200 + 96;
        let open_ref = make_seat(0x51, "OpenSeat", open_hex);
        let mut open_people = vec![BTreeMap::from([(person_a, vec![(person_hex, None)])])];
        let mut open_spots = vec![crate::placements::MarkerSpot {
            reference: open_ref.form.to_string(),
            elevation: 0,
            hex: open_hex,
        }];
        let open_claims = BTreeMap::from([(
            open_ref.form.to_string(),
            vec![StayClaim {
                person: person_b.clone(),
                hours: None,
            }],
        )]);
        let (open_notes, open_counts) = place_markers_avoiding_cuts(
            70.0,
            &mut open_spots,
            std::slice::from_ref(&open_ref),
            std::slice::from_ref(&walk),
            &objects,
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &open_claims,
            &mut open_people,
            true,
        );
        assert_eq!(open_spots[0].hex, open_hex);
        assert_eq!(open_counts.moved, 0);
        assert_eq!(open_counts.kept, 0);
        assert!(open_notes.is_empty());

        // When every free walkable hex cuts (3-hex line with exits at both ends),
        // the seat stays and is counted as kept.
        let line_hexes = [120 * 200 + 99, 120 * 200 + 100, 120 * 200 + 101];
        let mut line_walk = vec![false; 40_000];
        for h in line_hexes {
            line_walk[h as usize] = true;
        }
        let line_seat = make_seat(0x52, "LineSeat", line_hexes[1]);
        let line_exits = vec![
            crate::placements::ExitFact {
                door: "test.esm:000081".to_owned(),
                elevation: 0,
                hex: line_hexes[0],
                to: "a".to_owned(),
                grids: vec![line_hexes[0]],
            },
            crate::placements::ExitFact {
                door: "test.esm:000082".to_owned(),
                elevation: 0,
                hex: line_hexes[2],
                to: "b".to_owned(),
                grids: vec![line_hexes[2]],
            },
        ];
        let line_needed = vec![BTreeSet::from([line_hexes[0], line_hexes[2]])];
        let mut line_people = vec![BTreeMap::new()];
        let mut line_spots = vec![crate::placements::MarkerSpot {
            reference: line_seat.form.to_string(),
            elevation: 0,
            hex: line_hexes[1],
        }];
        let line_claims = BTreeMap::from([(
            line_seat.form.to_string(),
            vec![StayClaim {
                person: person_b,
                hours: None,
            }],
        )]);
        let (line_notes, line_counts) = place_markers_avoiding_cuts(
            70.0,
            &mut line_spots,
            std::slice::from_ref(&line_seat),
            std::slice::from_ref(&line_walk),
            &[],
            &line_exits,
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &line_needed,
            &line_claims,
            &mut line_people,
            true,
        );
        assert_eq!(line_spots[0].hex, line_hexes[1]);
        assert_eq!(line_counts.moved, 0);
        assert_eq!(line_counts.kept, 1);
        assert!(line_notes[0].contains("no free hex avoids it"));
    }

    #[test]
    fn a_nook_marker_is_spared_when_only_one_side_holds_needed_things() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        let mut walk = vec![false; 40_000];
        for r in 98..=103 {
            for c in 96..=104 {
                walk[r * 200 + c] = true;
            }
        }
        let neck = 97 * 200 + 100;
        let mouth = 96 * 200 + 100;
        let nook = 95 * 200 + 100;
        walk[neck as usize] = true;
        walk[mouth as usize] = true;
        walk[nook as usize] = true;
        let exit_hex = 102 * 200 + 100;
        let tile = frame.hex_centre_tile(mouth).unwrap();
        let [sx, sy] = frame.source_of_tile(tile);
        let seat_ref = mir::Reference {
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x60,
            },
            editor_id: Some("NookSeat".to_owned()),
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Persistent,
            base: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x90,
            },
            base_kind: Some("FURN".to_owned()),
            base_editor_id: Some("Chair".to_owned()),
            model: None,
            mesh: None,
            transform: mir::Transform {
                position: [sx as f32, sy as f32, 0.0],
                rotation: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            owner: None,
            trigger_volume: false,
            armed: None,
            primitive: None,
        };
        let stay_places = BTreeMap::from([(
            seat_ref.form.to_string(),
            vec![StayClaim {
                person: "test.esm:000040".to_owned(),
                hours: None,
            }],
        )]);
        let mut spots = vec![crate::placements::MarkerSpot {
            reference: seat_ref.form.to_string(),
            elevation: 0,
            hex: mouth,
        }];
        let mut placed_people = vec![BTreeMap::new()];
        let (notes, counts) = place_markers_avoiding_cuts(
            75.0,
            &mut spots,
            std::slice::from_ref(&seat_ref),
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &[BTreeSet::from([exit_hex])],
            &stay_places,
            &mut placed_people,
            true,
        );
        assert_eq!(spots[0].hex, mouth);
        assert_eq!(counts.moved, 0);
        assert_eq!(counts.kept, 0);
        assert_eq!(counts.spared, 1);
        assert!(notes.is_empty());
    }

    #[test]
    fn one_person_with_two_places_and_disjoint_hours_do_not_block() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        let mut walk = vec![false; 40_000];
        for r in 96..=103 {
            for c in 94..=98 {
                walk[r * 200 + c] = true;
            }
            for c in 102..=106 {
                walk[r * 200 + c] = true;
            }
        }
        for r in 99..=100 {
            for c in 99..=101 {
                walk[r * 200 + c] = true;
            }
        }
        let first_hex = 99 * 200 + 100;
        let second_hex = 100 * 200 + 100;
        let base_needed = vec![BTreeSet::from([100 * 200 + 95, 100 * 200 + 105])];
        let tile = frame.hex_centre_tile(second_hex).unwrap();
        let [sx, sy] = frame.source_of_tile(tile);
        let mk_ref = mir::Reference {
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x70,
            },
            editor_id: Some("SecondSpot".to_owned()),
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Persistent,
            base: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x90,
            },
            base_kind: Some("FURN".to_owned()),
            base_editor_id: Some("Chair".to_owned()),
            model: None,
            mesh: None,
            transform: mir::Transform {
                position: [sx as f32, sy as f32, 0.0],
                rotation: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            owner: None,
            trigger_volume: false,
            armed: None,
            primitive: None,
        };
        let p_a = "test.esm:0000a1".to_owned();
        let p_b = "test.esm:0000b1".to_owned();

        // Same person owns both hexes -> never blocks self.
        let mut spots_same = vec![crate::placements::MarkerSpot {
            reference: mk_ref.form.to_string(),
            elevation: 0,
            hex: second_hex,
        }];
        let mut placed_same = vec![BTreeMap::from([(p_a.clone(), vec![(first_hex, None)])])];
        let claims_same = BTreeMap::from([(
            mk_ref.form.to_string(),
            vec![StayClaim {
                person: p_a.clone(),
                hours: None,
            }],
        )]);
        let (_, counts_same) = place_markers_avoiding_cuts(
            75.0,
            &mut spots_same,
            std::slice::from_ref(&mk_ref),
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &claims_same,
            &mut placed_same,
            true,
        );
        assert_eq!(spots_same[0].hex, second_hex);
        assert_eq!(counts_same.moved, 0);

        // Two different people at disjoint hours (08..16 vs 20..04) -> do not meet.
        let day = schedule_hours_mask(Some(fnv_esm::PackageSchedule {
            month: -1,
            day_of_week: -1,
            date: 0,
            hour: 8,
            duration: 8,
        }));
        let night = schedule_hours_mask(Some(fnv_esm::PackageSchedule {
            month: -1,
            day_of_week: -1,
            date: 0,
            hour: 20,
            duration: 8,
        }));
        let mut spots_disjoint = vec![crate::placements::MarkerSpot {
            reference: mk_ref.form.to_string(),
            elevation: 0,
            hex: second_hex,
        }];
        let mut placed_disjoint = vec![BTreeMap::from([(p_a.clone(), vec![(first_hex, day)])])];
        let claims_disjoint = BTreeMap::from([(
            mk_ref.form.to_string(),
            vec![StayClaim {
                person: p_b.clone(),
                hours: night,
            }],
        )]);
        let (_, counts_disjoint) = place_markers_avoiding_cuts(
            75.0,
            &mut spots_disjoint,
            std::slice::from_ref(&mk_ref),
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &claims_disjoint,
            &mut placed_disjoint,
            true,
        );
        assert_eq!(spots_disjoint[0].hex, second_hex);
        assert_eq!(counts_disjoint.moved, 0);

        // Two different people at overlapping hours (08..16 vs 12..20) -> cuts and moves.
        let noon = schedule_hours_mask(Some(fnv_esm::PackageSchedule {
            month: -1,
            day_of_week: -1,
            date: 0,
            hour: 12,
            duration: 8,
        }));
        let mut spots_overlap = vec![crate::placements::MarkerSpot {
            reference: mk_ref.form.to_string(),
            elevation: 0,
            hex: second_hex,
        }];
        let mut placed_overlap = vec![BTreeMap::from([(p_a, vec![(first_hex, day)])])];
        let claims_overlap = BTreeMap::from([(
            mk_ref.form.to_string(),
            vec![StayClaim {
                person: p_b,
                hours: noon,
            }],
        )]);
        let (_, counts_overlap) = place_markers_avoiding_cuts(
            75.0,
            &mut spots_overlap,
            std::slice::from_ref(&mk_ref),
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &claims_overlap,
            &mut placed_overlap,
            true,
        );
        assert_ne!(spots_overlap[0].hex, second_hex);
        assert_eq!(counts_overlap.moved, 1);
    }

    #[test]
    fn a_player_arrival_marker_stays_where_it_was() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        let line = [100 * 200 + 99, 100 * 200 + 100, 100 * 200 + 101];
        let mut walk = vec![false; 40_000];
        for h in line {
            walk[h as usize] = true;
        }
        let tile = frame.hex_centre_tile(line[1]).unwrap();
        let [sx, sy] = frame.source_of_tile(tile);
        let arr_ref = mir::Reference {
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x80,
            },
            editor_id: Some("ArrivalSpot".to_owned()),
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Persistent,
            base: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x34,
            },
            base_kind: Some("STAT".to_owned()),
            base_editor_id: Some("MarkerHeading".to_owned()),
            model: None,
            mesh: None,
            transform: mir::Transform {
                position: [sx as f32, sy as f32, 0.0],
                rotation: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            owner: None,
            trigger_volume: false,
            armed: None,
            primitive: None,
        };
        let player_dest_refs = BTreeSet::from([arr_ref.form.to_string()]);
        let stay_places = BTreeMap::from([(
            arr_ref.form.to_string(),
            vec![StayClaim {
                person: "test.esm:000040".to_owned(),
                hours: None,
            }],
        )]);
        let mut spots = vec![crate::placements::MarkerSpot {
            reference: arr_ref.form.to_string(),
            elevation: 0,
            hex: line[1],
        }];
        let mut placed_people = vec![BTreeMap::new()];
        let (notes, counts) = place_markers_avoiding_cuts(
            75.0,
            &mut spots,
            std::slice::from_ref(&arr_ref),
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &player_dest_refs,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &player_dest_refs,
            &[BTreeSet::from([line[1]])],
            &[BTreeSet::from([line[0], line[2]])],
            &stay_places,
            &mut placed_people,
            true,
        );
        assert_eq!(spots[0].hex, line[1]);
        assert_eq!(counts, map_builder::PlaceCutCounts::default());
        assert!(notes.is_empty());
    }

    #[test]
    fn two_decided_seats_of_different_people_do_not_cut_together() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        // Two rooms joined by a 2-hex vertical neck at (row 100, col 100) and
        // (row 101, col 100). Two people spawn away from the neck on side hexes
        // and each has an unscheduled FURN seat at one of the two neck hexes.
        let mut walk = vec![false; 40_000];
        let mut west = Vec::new();
        let mut east = Vec::new();
        for r in 98..=103 {
            for c in 96..=99 {
                let h = r * 200 + c;
                walk[h as usize] = true;
                west.push(h);
            }
            for c in 101..=104 {
                let h = r * 200 + c;
                walk[h as usize] = true;
                east.push(h);
            }
        }
        let neck_a = 100 * 200 + 100;
        let neck_b = 101 * 200 + 100;
        walk[neck_a as usize] = true;
        walk[neck_b as usize] = true;

        let make_seat = |local_id: u32, editor_id: &str, hex: i32| {
            let tile = frame.hex_centre_tile(hex).unwrap();
            let [sx, sy] = frame.source_of_tile(tile);
            mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id,
                },
                editor_id: Some(editor_id.to_owned()),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x90,
                },
                base_kind: Some("FURN".to_owned()),
                base_editor_id: Some("Chair".to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [sx as f32, sy as f32, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: None,
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            }
        };

        let seat_a = make_seat(0x61, "SeatA", neck_a);
        let seat_b = make_seat(0x62, "SeatB", neck_b);
        let p_a = "test.esm:0000c1".to_owned();
        let p_b = "test.esm:0000c2".to_owned();
        let spawn_a = 98 * 200 + 96;
        let spawn_b = 103 * 200 + 104;
        let refs = vec![seat_a.clone(), seat_b.clone()];
        let stay_places = BTreeMap::from([
            (
                seat_a.form.to_string(),
                vec![StayClaim {
                    person: p_a.clone(),
                    hours: None,
                }],
            ),
            (
                seat_b.form.to_string(),
                vec![StayClaim {
                    person: p_b.clone(),
                    hours: None,
                }],
            ),
        ]);
        let mut spots = vec![
            crate::placements::MarkerSpot {
                reference: seat_a.form.to_string(),
                elevation: 0,
                hex: neck_a,
            },
            crate::placements::MarkerSpot {
                reference: seat_b.form.to_string(),
                elevation: 0,
                hex: neck_b,
            },
        ];
        let mut placed_people = vec![BTreeMap::from([
            (p_a, vec![(spawn_a, None)]),
            (p_b, vec![(spawn_b, None)]),
        ])];
        let need_west = west[0];
        let need_east = east[east.len() - 1];
        let base_needed = vec![BTreeSet::from([need_west, need_east])];

        let (_notes, counts) = place_markers_avoiding_cuts(
            75.0,
            &mut spots,
            &refs,
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &base_needed,
            &stay_places,
            &mut placed_people,
            true,
        );
        assert_eq!(spots[0].hex, neck_a);
        assert_ne!(spots[1].hex, neck_b);
        assert_eq!(counts.moved, 1);
    }

    #[test]
    fn a_blocked_seat_does_not_steal_an_unblocked_markers_own_hex() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        // A small room with a blocked center hex (row 100, col 100) adjacent
        // to both a free hex holding a relevant STAT marker (row 100, col 101)
        // and another empty free hex (row 100, col 99).
        let mut walk = vec![false; 40_000];
        for r in 98..=102 {
            for c in 98..=102 {
                walk[(r * 200 + c) as usize] = true;
            }
        }
        let blocked = 100 * 200 + 100;
        let own_hex = 100 * 200 + 101;
        walk[blocked as usize] = false;

        let make_ref = |local_id: u32, editor_id: &str, base_kind: &str, hex: i32| {
            let tile = frame.hex_centre_tile(hex).unwrap();
            let [sx, sy] = frame.source_of_tile(tile);
            mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id,
                },
                editor_id: Some(editor_id.to_owned()),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x90,
                },
                base_kind: Some(base_kind.to_owned()),
                base_editor_id: Some(base_kind.to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [sx as f32, sy as f32, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: None,
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            }
        };

        let seat = make_ref(0x71, "BlockedSeat", "FURN", blocked);
        let marker = make_ref(0x72, "UnblockedMarker", "STAT", own_hex);
        let person = "test.esm:0000d1".to_owned();
        let refs = vec![seat.clone(), marker.clone()];
        let stay_places = BTreeMap::from([(
            seat.form.to_string(),
            vec![StayClaim {
                person: person.clone(),
                hours: None,
            }],
        )]);
        // Even though the seat is listed first and runs in an earlier pass,
        // it must not nudge onto the relevant marker's own free hex.
        let mut spots = vec![
            crate::placements::MarkerSpot {
                reference: seat.form.to_string(),
                elevation: 0,
                hex: blocked,
            },
            crate::placements::MarkerSpot {
                reference: marker.form.to_string(),
                elevation: 0,
                hex: own_hex,
            },
        ];
        let mut placed_people = vec![BTreeMap::from([(person, vec![(98 * 200 + 98, None)])])];
        let referenced_keys = BTreeSet::from([marker.form.to_string()]);
        // Make own_hex strictly closer in source space to the seat's target
        // position so without reservation the seat would prefer own_hex.
        let tile_own = frame.hex_centre_tile(own_hex).unwrap();
        let [ox, oy] = frame.source_of_tile(tile_own);
        let tile_blk = frame.hex_centre_tile(blocked).unwrap();
        let [bx, by] = frame.source_of_tile(tile_blk);
        let mut refs = refs;
        refs[0].transform.position = [(bx + ox) as f32 * 0.5, (by + oy) as f32 * 0.5, 0.0];

        let (_notes, counts) = place_markers_avoiding_cuts(
            110.0,
            &mut spots,
            &refs,
            std::slice::from_ref(&walk),
            &[],
            &[],
            &frame,
            &referenced_keys,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[BTreeSet::new()],
            &[BTreeSet::new()],
            &stay_places,
            &mut placed_people,
            true,
        );
        assert_eq!(spots[1].hex, own_hex);
        assert_ne!(spots[0].hex, own_hex);
        assert_ne!(spots[0].hex, blocked);
        assert!(
            map_builder::walk::neighbours(blocked).any(|nb| nb == spots[0].hex),
            "seat should move to an adjacent free hex instead of stealing {own_hex}, got {}",
            spots[0].hex
        );
        assert_eq!(counts.moved, 0);
    }

    #[test]
    fn a_floor_no_way_leads_to_is_not_joined() {
        let stair = |elevation| map_builder::LinkReport {
            kind: map_builder::LinkKind::Stairs,
            from: "levels 0-2 #1".into(),
            elevation,
            door_hex: None,
            grid_hexes: vec![100],
            grid_steps: 1,
            to_file: "maps/a.map".into(),
            to_number: 1,
            to_elevation: 2 - elevation,
            to_hex: 100,
            to_orientation: 0,
            returns: true,
            why_one_way: None,
        };
        assert_eq!(joined_elevations(0, &[]), BTreeSet::from([0]));
        assert_eq!(
            joined_elevations(0, &[stair(0), stair(2)]),
            BTreeSet::from([0, 2]),
            "elevation 1 has no way up"
        );
    }

    #[test]
    fn out_of_window_markers_snap_to_nearest_walkable_hex() {
        let cal = foundry_render::Calibration::default();
        let projection = Projection::new(&cal).unwrap();
        let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();

        // Point inside the window has distance 0; a point 722 units east of
        // the window edge has distance 722.
        assert_eq!(distance_to_window(&window, 0.0, 0.0), 0.0);
        let east_outside = window.x_west + window.size + 722.0;
        assert!((distance_to_window(&window, east_outside, 0.0) - 722.0).abs() < 1e-3);

        // Two walkable hexes: one near the west edge and one near the east edge.
        let west_hex = frame.hex_of_source(-5000.0, 0.0).unwrap();
        let east_hex = frame.hex_of_source(5000.0, 0.0).unwrap();
        assert_ne!(west_hex, east_hex);
        let mut walk = vec![false; 40_000];
        walk[west_hex as usize] = true;
        walk[east_hex as usize] = true;

        // A marker outside the east edge snaps onto `east_hex` on elevation 0.
        assert_eq!(
            snap_out_of_window_marker_hex(
                &frame,
                std::slice::from_ref(&walk),
                0,
                f64::from(east_outside),
                0.0
            ),
            Some((0, east_hex))
        );
        // A marker outside the west edge snaps onto `west_hex`.
        let west_outside = window.x_west - 1500.0;
        assert_eq!(
            snap_out_of_window_marker_hex(
                &frame,
                std::slice::from_ref(&walk),
                0,
                f64::from(west_outside),
                0.0
            ),
            Some((0, west_hex))
        );
        // When the requested elevation has no walkable hexes, falls back to elevation 0.
        let empty = vec![false; 40_000];
        assert_eq!(
            snap_out_of_window_marker_hex(&frame, &[walk, empty], 1, f64::from(east_outside), 0.0),
            Some((0, east_hex))
        );
    }

    fn write_synthetic_interior_mir(
        dir: &Path,
        editor_id: &str,
        half_x: f32,
        half_y: f32,
        door_xs: &[f32],
    ) -> Mir {
        let form = mir::FormKey {
            plugin: "test.esm".to_owned(),
            local_id: 0x1001,
        };
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        let cols = 36usize;
        let rows = 4usize;
        let dx = (2.0 * half_x) / cols as f32;
        let dy = (2.0 * half_y) / rows as f32;
        for r in 0..=rows {
            for c in 0..=cols {
                vertices.push([-half_x + c as f32 * dx, -half_y + r as f32 * dy, 0.0]);
            }
        }
        for r in 0..rows {
            for c in 0..cols {
                let v00 = (r * (cols + 1) + c) as u32;
                let v10 = v00 + 1;
                let v01 = ((r + 1) * (cols + 1) + c) as u32;
                let v11 = v01 + 1;
                triangles.push(mir::NavTriangleDoc {
                    vertices: [v00, v10, v11],
                    links: [-1, -1, -1],
                    flags: 0,
                });
                triangles.push(mir::NavTriangleDoc {
                    vertices: [v00, v11, v01],
                    links: [-1, -1, -1],
                    flags: 0,
                });
            }
        }
        let references: Vec<mir::Reference> = door_xs
            .iter()
            .enumerate()
            .map(|(i, &x)| mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x2000 + i as u32,
                },
                editor_id: Some(format!("TestDoor{i}")),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x20,
                },
                base_kind: Some("DOOR".to_owned()),
                base_editor_id: Some("TestDoorBase".to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [x, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: Some(mir::TeleportDoc {
                    door: mir::FormKey {
                        plugin: "test.esm".to_owned(),
                        local_id: 0x3000 + i as u32,
                    },
                    cell: None,
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                }),
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            })
            .collect();
        let doc = mir::CellDoc {
            schema_version: mir::SCHEMA_VERSION,
            form: form.clone(),
            editor_id: Some(editor_id.to_owned()),
            name: Some(editor_id.to_owned()),
            location: mir::CellLocation::Interior,
            flags: 1,
            water_height: None,
            land: None,
            references,
            navmeshes: vec![mir::NavmeshDoc {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x1100,
                },
                vertices,
                triangles,
                cover_triangles: Vec::new(),
                door_links: Vec::new(),
                external_links: Vec::new(),
            }],
        };
        let install = tempfile::tempdir().unwrap();
        let town = mir::fixture::mini_town(install.path());
        mir::extract(&town.options(dir, 1)).unwrap();
        let id = editor_id.to_ascii_lowercase();
        let cell_path = dir.join("interiors").join(format!("{id}.json"));
        std::fs::create_dir_all(cell_path.parent().unwrap()).unwrap();
        std::fs::write(&cell_path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let manifest = serde_json::json!({
            "schema_version": mir::SCHEMA_VERSION,
            "slice": mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 1,
            },
            "raw_store": "none",
            "plugins": [],
            "archives": [],
            "cells": [],
            "interiors": [mir::InteriorEntry {
                id,
                form,
                depth: 1,
            }],
            "meshes": {},
            "textures": {},
            "mesh_info": {},
            "texture_info": {}
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        Mir::open(dir).unwrap()
    }

    fn synthetic_interior_inputs(dir: &Path, editor_id: &str, stem: &str) -> (Inputs, LayerMap) {
        let slice = SliceSpec::from_toml(&format!(
            "name = \"{stem}\"\ngame = \"fnv\"\nplugins = [\"test.esm\"]\n\
             worldspace = \"TestWorld\"\nx = [0, 0]\ny = [0, 0]\n\
             map = \"{stem}\"\ninterior = \"{editor_id}\"\nstoreys = \"auto\"\n"
        ))
        .unwrap();
        let inputs = Inputs {
            data_dir: dir.to_path_buf(),
            game: mir::GameVariant::FalloutNewVegas,
            f2: dir.to_path_buf(),
            f2_master: None,
            out: dir.to_path_buf(),
            slice: slice.clone(),
            jobs: 1,
            calibration: foundry_render::Calibration::default(),
            backend: foundry_render::Backend::Cpu,
            outline: false,
            standalone: false,
            declutter: None,
            loot: None,
            rebalance: None,
            slice_file: None,
            critter: crate::config::CritterSettings::default(),
            layer: None,
            with_interiors: false,
            cache_dir: None,
            sim: transpile::ir::SimConfig::default(),
            readability_cli: crate::readability::ReadabilitySpec::default(),
            render_target_cli: None,
            backdrop_cli: crate::target_b::BackdropSpec::default(),
            logic_only: true,
        };
        let map = LayerMap {
            slice,
            automatic: false,
            hub: false,
            hub_options: hub::HubOptions::default(),
            rendered_slice: None,
        };
        (inputs, map)
    }

    /// Four storeys over each other, 300 apart, a ramp from each to the
    /// next: the one left out is planned behind every other map, with the
    /// person who stands there, and the stair leads to it.
    #[test]
    fn the_storey_a_map_leaves_out_is_a_map_behind_the_others() {
        let dir = tempfile::tempdir().unwrap();
        write_synthetic_interior_mir(dir.path(), "TestHall", 1_000.0, 1_000.0, &[0.0]);
        let path = dir.path().join("interiors/testhall.json");
        let mut doc: mir::CellDoc = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let person = |n: u32, z: f32| {
            let mut r = doc.references[0].clone();
            r.form = mir::FormKey::new("test.esm", n);
            r.editor_id = None;
            r.kind = mir::RefKind::Npc;
            r.base_kind = Some("NPC_".to_owned());
            r.teleport = None;
            r.transform.position = [100.0, 100.0, z];
            r
        };
        let people = [person(0x3000, 600.0), person(0x3001, 900.0)];
        doc.references.extend(people);
        let mesh = &mut doc.navmeshes[0];
        mesh.vertices.clear();
        mesh.triangles.clear();
        let mut quad = |corners: [[f32; 3]; 4]| {
            let n = mesh.vertices.len() as u32;
            mesh.vertices.extend(corners);
            for vertices in [[n, n + 1, n + 2], [n, n + 2, n + 3]] {
                mesh.triangles.push(mir::NavTriangleDoc {
                    vertices,
                    links: [-1, -1, -1],
                    flags: 0,
                });
            }
        };
        for k in 0..4 {
            let z = 300.0 * k as f32;
            quad([
                [-1000.0, -1000.0, z],
                [1000.0, -1000.0, z],
                [1000.0, 1000.0, z],
                [-1000.0, 1000.0, z],
            ]);
            if k < 3 {
                let x = -700.0 + 400.0 * k as f32;
                quad([
                    [x, -500.0, z],
                    [x + 300.0, -500.0, z + 300.0],
                    [x + 300.0, -300.0, z + 300.0],
                    [x, -300.0, z],
                ]);
            }
        }
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let mir = Mir::open(dir.path()).unwrap();
        let (inputs, map) = synthetic_interior_inputs(dir.path(), "TestHall", "testhall");
        let mut second = map.clone();
        second.slice.map = Some("other".to_owned());
        let planned = plan(
            &inputs,
            &mir,
            &[map, second],
            None,
            Some(r#"{"limits":{"first_map":151}}"#),
        )
        .unwrap();
        let stems: Vec<&str> = planned.maps.iter().map(|m| m.stem.as_str()).collect();
        assert_eq!(stems, ["testhall", "other", "testllu2", "otheru2"]);
        let holds = |m: usize, n: u32| {
            let form = mir::FormKey::new("test.esm", n);
            let map = &planned.maps[m];
            let own = map.references.iter().any(|r| r.form == form);
            let cells = map.cells.iter().chain(&map.builder_cells);
            for cell in cells {
                assert_eq!(cell.references.iter().any(|r| r.form == form), own);
            }
            own
        };
        assert!(holds(0, 0x2000) && holds(0, 0x3000) && !holds(0, 0x3001));
        assert!(!holds(2, 0x2000) && !holds(2, 0x3000) && holds(2, 0x3001));
        assert_eq!(planned.maps[0].runs.len(), 3);
        assert_eq!(planned.maps[2].runs.len(), 1);
        let ways: Vec<[(usize, u8); 2]> = planned
            .stairs
            .iter()
            .map(|s| s.ends.each_ref().map(|e| (e.map, e.elevation)))
            .collect();
        assert!(ways.contains(&[(0, 2), (2, 0)]), "{ways:?}");
        assert!(
            !ways
                .iter()
                .any(|w| w.contains(&(1, 0)) && w.contains(&(2, 0)))
        );
        let entry = planned.maps[2].interior.as_ref().unwrap().entrance_near;
        let frame =
            map_builder::walk::Frame::new(&planned.maps[2].window, &planned.maps[2].projection)
                .unwrap();
        let hex = entry.and_then(|[x, y]| frame.hex_of_source(f64::from(x), f64::from(y)));
        assert!(hex.is_some_and(map_builder::inside_view_border));
    }

    /// What two elevations' cuts keep stays on its own floor's only.
    #[test]
    fn a_usable_object_in_two_islands_boxes_stands_once() {
        let dir = tempfile::tempdir().unwrap();
        let mir = write_synthetic_interior_mir(dir.path(), "TestHall", 1_000.0, 1_000.0, &[0.0]);
        let (inputs, map) = synthetic_interior_inputs(dir.path(), "TestHall", "testhall");
        let world = Some(r#"{"limits":{"first_map":151}}"#);
        let planned = plan(&inputs, &mir, std::slice::from_ref(&map), None, world).unwrap();
        let one = &planned.maps[0];
        let mesh = std::fs::read_dir(dir.path().join("meshes"))
            .unwrap()
            .filter_map(|f| f.unwrap().file_name().into_string().ok())
            .filter_map(|n| Some(n.strip_suffix(".glb")?.to_owned()))
            .find(|h| mir.mesh(h).is_ok_and(|m| !m.primitives.is_empty()))
            .expect("the fixture's extract has a mesh");
        let thing = |n: u32, kind: &str| {
            let mut r = one.references[0].clone();
            r.form = mir::FormKey::new("test.esm", n);
            r.base_kind = Some(kind.to_owned());
            r.teleport = None;
            r.mesh = Some(mesh.clone());
            r.transform.position = [0.0, 0.0, 300.0];
            r
        };
        // A door on the upper floor, a statue beside it, and a box on a
        // floor nobody walks: each built on both elevations.
        let mut far = thing(0x4002, "CONT");
        far.transform.position = [90_000.0, 0.0, 300.0];
        let references = [thing(0x4000, "DOOR"), thing(0x4001, "STAT"), far];
        let floor = |z: f32, elevation| crate::handdown::Surface {
            corners: [[-900.0, -900.0, z], [900.0, -900.0, z], [0.0, 900.0, z]],
            elevation: Some(elevation),
        };
        let mut cut = map_slicer::InteriorSlice {
            floor_z: 0.0,
            ..one.runs[0].slicer_config.interior.clone().unwrap()
        };
        cut.cut_height = 10_000.0;
        cut.hang_clearance = 10_000.0;
        cut.floor_band[0] = -10_000.0;
        let mut runs: Vec<Run> = (0..2u8)
            .map(|e| {
                let mut run = empty_run(format!("elevation {e}"), String::new(), e);
                run.references = references.to_vec();
                run.slicer_config = one.runs[0].slicer_config.clone();
                run.slicer_config.interior = Some(cut.clone());
                run
            })
            .collect();
        let config = runs[0].slicer_config.clone();
        let surfaces = || vec![floor(0.0, 0), floor(300.0, 1)];
        let lines = one_elevation_each(&mir, &config, &references, surfaces, &mut runs);
        let on =
            |e: usize| -> Vec<u32> { runs[e].references.iter().map(|r| r.form.local_id).collect() };
        assert_eq!(on(0), [0x4001, 0x4002]);
        assert_eq!(on(1), [0x4000, 0x4001, 0x4002]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("test.esm:004000 (DOOR, elevation 1)"));
    }

    /// A floor-mounted interactive object whose mesh carries an under-floor
    /// shaft extending toward the storey below stays on its own floor's
    /// elevation rather than being reassigned to the lower storey (contracts
    /// 14.209).
    #[test]
    fn one_elevation_each_keeps_floor_mounted_object_with_under_floor_shaft_on_its_own_storey() {
        let dir = tempfile::tempdir().unwrap();
        let mir = write_synthetic_interior_mir(dir.path(), "TestHall", 1_000.0, 1_000.0, &[0.0]);
        let (inputs, map) = synthetic_interior_inputs(dir.path(), "TestHall", "testhall");
        let world = Some(r#"{"limits":{"first_map":151}}"#);
        let planned = plan(&inputs, &mir, std::slice::from_ref(&map), None, world).unwrap();
        let one = &planned.maps[0];
        // Write a textured mesh spanning z in [-135, +48] around origin (like a desk over a shaft).
        let shaft_mesh = nif::StaticMesh {
            primitives: vec![nif::Primitive {
                positions: vec![
                    [-60.0, -60.0, -135.0],
                    [60.0, -60.0, -135.0],
                    [60.0, 60.0, 48.0],
                    [-60.0, 60.0, 48.0],
                ],
                normals: Some(vec![[0.0, 0.0, 1.0]; 4]),
                uvs: Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
                indices: vec![0, 1, 2, 0, 2, 3],
                material: nif::Material {
                    textures: vec!["textures\\white.dds".to_owned()],
                    ..nif::Material::default()
                },
                ..nif::Primitive::default()
            }],
            ..nif::StaticMesh::default()
        };
        let shaft_hash = "f120100000000000000000000000000000000000000000000000000000000001";
        let glb = nif::glb::write(&shaft_mesh);
        std::fs::write(
            dir.path().join("meshes").join(format!("{shaft_hash}.glb")),
            glb,
        )
        .unwrap();
        // Also update mir manifest.json mesh_info so sliced_bounds_z sees [-135, +48].
        let manifest_path = dir.path().join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        manifest["mesh_info"][shaft_hash] = serde_json::json!({
            "primitives": 1,
            "vertices": 24,
            "triangles": 12,
            "bounds": [[-60.0, -60.0, -135.0], [60.0, 60.0, 48.0]],
            "textures": [],
            "skipped_blocks": {},
            "collision": false,
            "skinned_primitives": 0
        });
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let mir = mir::Mir::open(dir.path()).unwrap();

        let make_ref = |n: u32, origin_z: f32| {
            let mut r = one.references[0].clone();
            r.form = mir::FormKey::new("test.esm", n);
            r.base_kind = Some("ACTI".to_owned());
            r.teleport = None;
            r.mesh = Some(shaft_hash.to_owned());
            r.transform.position = [0.0, 0.0, origin_z];
            r
        };
        // Desk on elevation 1 (z = 256): bounds [121, 304] reach elevation 0 eyes (120).
        // Broken door/panel on elevation 0 (z = 0): bounds [-135, 48] sit on elevation 0.
        let references = [make_ref(0x5001, 256.0), make_ref(0x5002, 0.0)];
        let floor = |z: f32, elevation| crate::handdown::Surface {
            corners: [[-900.0, -900.0, z], [900.0, -900.0, z], [0.0, 900.0, z]],
            elevation: Some(elevation),
        };
        let mut cut = map_slicer::InteriorSlice {
            floor_z: 0.0,
            ..one.runs[0].slicer_config.interior.clone().unwrap()
        };
        cut.cut_height = 10_000.0;
        cut.hang_clearance = 10_000.0;
        cut.floor_band[0] = -10_000.0;
        let mut runs: Vec<Run> = (0..2u8)
            .map(|e| {
                let mut run = empty_run(format!("elevation {e}"), String::new(), e);
                run.references = references.to_vec();
                run.slicer_config = one.runs[0].slicer_config.clone();
                run.slicer_config.interior = Some(cut.clone());
                run
            })
            .collect();
        let config = runs[0].slicer_config.clone();
        let surfaces = || vec![floor(0.0, 0), floor(256.0, 1)];
        let lines = one_elevation_each(&mir, &config, &references, surfaces, &mut runs);
        let on =
            |e: usize| -> Vec<u32> { runs[e].references.iter().map(|r| r.form.local_id).collect() };
        assert_eq!(on(0), [0x5002], "elevation 0 keeps only the floor-0 object");
        assert_eq!(on(1), [0x5001], "elevation 1 keeps the desk over the shaft");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("test.esm:005001 (ACTI, elevation 1)"));
        assert!(lines[0].contains("test.esm:005002 (ACTI, elevation 0)"));
    }

    #[test]
    fn wide_world_interior_splits_into_districts_under_view_box_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mir = write_synthetic_interior_mir(
            dir.path(),
            "TestHall",
            9_000.0,
            1_000.0,
            &[-8_500.0, 8_500.0],
        );
        let (inputs, map) = synthetic_interior_inputs(dir.path(), "TestHall", "testhall");
        let planned = plan(
            &inputs,
            &mir,
            std::slice::from_ref(&map),
            None,
            Some(r#"{"limits":{"first_map":151}}"#),
        )
        .unwrap();

        assert_eq!(
            planned.maps.len(),
            2,
            "18,000-unit interior (> 127 u/hex) must split into 2 districts"
        );
        assert_eq!(planned.maps[0].stem, "testhall");
        assert_eq!(planned.maps[1].stem, "testha02");
        assert!(planned.taken_stems.contains("testha02"));
        for (k, m) in planned.maps.iter().enumerate() {
            assert!(
                m.readability.units_per_hex <= MAX_VIEW_BOX_UNITS_PER_HEX,
                "district {k} units_per_hex {} exceeds cap {}",
                m.readability.units_per_hex,
                MAX_VIEW_BOX_UNITS_PER_HEX
            );
            let d = m.district.as_ref().expect("district metadata set");
            assert_eq!(d.split.name, "testhall");
            assert_eq!(d.index, k);
            assert_eq!(d.of, 2);
            let frame = map_builder::walk::Frame::new(&m.window, &m.projection).unwrap();
            let masks = map_builder::districts::district_masks(&frame, &d.split, k);
            let walkers = m.runs[0]
                .slicer_config
                .landmark_walkers
                .as_ref()
                .unwrap_or(&m.runs[0].slicer_config.open_hexes);
            let owned = walkers.iter().filter(|&&h| masks.owned[h as usize]).count();
            let clipped = walkers
                .iter()
                .filter(|&&h| !masks.owned[h as usize] && masks.owner[h as usize] == Some(k))
                .count();
            let foreign_adj = walkers
                .iter()
                .filter(|&&h| {
                    masks.owned[h as usize]
                        && map_builder::walk::neighbours(h).any(|n| {
                            walkers.contains(&n)
                                && masks.owner[n as usize].is_some_and(|other| other != k)
                        })
                })
                .count();
            assert!(owned > 0, "district {k} must own walkable ground");
            assert_eq!(clipped, 0, "district {k} must clip 0 walkable hexes");
            assert!(
                foreign_adj > 0,
                "district {k} must border the partner district across a walkable seam"
            );
        }
        // Each teleport door is owned by exactly one district and lies inside
        // that district's view border.
        for x in [-8_500.0, 8_500.0] {
            let owners: Vec<usize> = planned
                .maps
                .iter()
                .enumerate()
                .filter_map(|(k, m)| {
                    let d = m.district.as_ref()?;
                    (d.split.owner_of([x, 0.0]) == Some(k)).then_some(k)
                })
                .collect();
            assert_eq!(owners.len(), 1, "door at x={x} must have 1 owner");
            let m = &planned.maps[owners[0]];
            let frame = map_builder::walk::Frame::new(&m.window, &m.projection).unwrap();
            let hex = frame
                .hex_of_source(x, 0.0)
                .expect("door inside owner window");
            assert!(
                map_builder::inside_view_border(hex),
                "door at x={x} (hex {hex}) must lie inside owner's inside_view_border"
            );
        }
    }

    #[test]
    fn medium_world_interior_refits_single_map_up_to_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mir = write_synthetic_interior_mir(
            dir.path(),
            "MidHall",
            6_000.0,
            1_000.0,
            &[-5_500.0, 5_500.0],
        );
        let (inputs, map) = synthetic_interior_inputs(dir.path(), "MidHall", "midhall");
        let planned = plan(
            &inputs,
            &mir,
            std::slice::from_ref(&map),
            None,
            Some(r#"{"limits":{"first_map":151}}"#),
        )
        .unwrap();

        assert_eq!(
            planned.maps.len(),
            1,
            "12,000-unit interior (<= 127 u/hex) must stay a single map"
        );
        let m = &planned.maps[0];
        assert!(m.district.is_none());
        assert!(
            m.readability.units_per_hex <= MAX_VIEW_BOX_UNITS_PER_HEX,
            "units_per_hex {} must stay <= cap",
            m.readability.units_per_hex
        );
        let frame = map_builder::walk::Frame::new(&m.window, &m.projection).unwrap();
        for x in [-5_500.0, 5_500.0] {
            let hex = frame
                .hex_of_source(x, 0.0)
                .expect("door lies inside fitted window");
            assert!(
                map_builder::inside_view_border(hex),
                "door at x={x} (hex {hex}) must lie inside inside_view_border"
            );
        }
    }

    #[test]
    fn next_district_stem_is_stable_for_numbered_collision_stems() {
        let taken = BTreeSet::from(["wing15".to_owned(), "testhall".to_owned()]);
        assert_eq!(next_district_stem("wing15", 1, &taken), "wing15d2");
        assert_eq!(next_district_stem("wing15", 2, &taken), "wing15d3");
        assert_eq!(next_district_stem("testhall", 1, &taken), "testha02");
    }

    #[test]
    fn crowded_void_separated_interior_splits_below_single_map_cap() {
        // Two void-separated wings spanning 12,000 units (which would fit on
        // one map at ~112 u/hex <= 127), with one compact 1,000x1,000 wing
        // holding 12 actors (< 12 navmesh hexes/actor above 83 u/hex). The
        // crowding rule must split across the void into 2 districts at <= 83
        // u/hex so the crowded wing keeps its floor space.
        let dir = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let town = mir::fixture::mini_town(install.path());
        mir::extract(&town.options(dir.path(), 1)).unwrap();

        let make_grid = |x0: f32, x1: f32, y0: f32, y1: f32, z: f32, nx: usize, ny: usize| {
            let mut vertices = Vec::new();
            let mut triangles = Vec::new();
            let dx = (x1 - x0) / nx as f32;
            let dy = (y1 - y0) / ny as f32;
            for iy in 0..=ny {
                for ix in 0..=nx {
                    vertices.push([x0 + ix as f32 * dx, y0 + iy as f32 * dy, z]);
                }
            }
            let stride = (nx + 1) as u32;
            for iy in 0..ny as u32 {
                for ix in 0..nx as u32 {
                    let v00 = iy * stride + ix;
                    let v10 = v00 + 1;
                    let v01 = v00 + stride;
                    let v11 = v01 + 1;
                    triangles.push(mir::NavTriangleDoc {
                        vertices: [v00, v10, v11],
                        links: [-1, -1, -1],
                        flags: 0,
                    });
                    triangles.push(mir::NavTriangleDoc {
                        vertices: [v00, v11, v01],
                        links: [-1, -1, -1],
                        flags: 0,
                    });
                }
            }
            (vertices, triangles)
        };
        let (v_west, t_west) = make_grid(-6_000.0, -4_500.0, -750.0, 750.0, 0.0, 8, 8);
        let (v_east, t_east) = make_grid(5_000.0, 6_000.0, -500.0, 500.0, 0.0, 6, 6);

        let mut references = Vec::new();
        for (i, x) in [-5_250.0_f32, 5_500.0_f32].iter().enumerate() {
            references.push(mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x2000 + i as u32,
                },
                editor_id: Some(format!("WingDoor{i}")),
                kind: mir::RefKind::Object,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x20,
                },
                base_kind: Some("DOOR".to_owned()),
                base_editor_id: Some("WingDoorBase".to_owned()),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [*x, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: Some(mir::TeleportDoc {
                    door: mir::FormKey {
                        plugin: "test.esm".to_owned(),
                        local_id: 0x3000 + i as u32,
                    },
                    cell: None,
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                }),
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            });
        }
        // Place 12 actors inside the compact east wing (area 1,000,000 units²).
        for i in 0..12u32 {
            let ax = 5_100.0 + (i % 4) as f32 * 200.0;
            let ay = -300.0 + (i / 4) as f32 * 250.0;
            references.push(mir::Reference {
                form: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x4000 + i,
                },
                editor_id: Some(format!("WingGuest{i}")),
                kind: mir::RefKind::Npc,
                group: mir::RefGroup::Persistent,
                base: mir::FormKey {
                    plugin: "test.esm".to_owned(),
                    local_id: 0x40 + i,
                },
                base_kind: Some("NPC_".to_owned()),
                base_editor_id: Some(format!("WingGuestBase{i}")),
                model: None,
                mesh: None,
                transform: mir::Transform {
                    position: [ax, ay, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: 1.0,
                },
                flags: mir::RefFlags::default(),
                teleport: None,
                enable_parent: None,
                lock: None,
                count: None,
                linked_ref: None,
                owner: None,
                trigger_volume: false,
                armed: None,
                primitive: None,
            });
        }

        let form = mir::FormKey {
            plugin: "test.esm".to_owned(),
            local_id: 0x1015,
        };
        let doc = mir::CellDoc {
            schema_version: mir::SCHEMA_VERSION,
            form: form.clone(),
            editor_id: Some("CrowdWing".to_owned()),
            name: Some("CrowdWing".to_owned()),
            location: mir::CellLocation::Interior,
            flags: 1,
            water_height: None,
            land: None,
            references,
            navmeshes: vec![
                mir::NavmeshDoc {
                    form: mir::FormKey {
                        plugin: "test.esm".to_owned(),
                        local_id: 0x1101,
                    },
                    vertices: v_west,
                    triangles: t_west,
                    cover_triangles: Vec::new(),
                    door_links: Vec::new(),
                    external_links: Vec::new(),
                },
                mir::NavmeshDoc {
                    form: mir::FormKey {
                        plugin: "test.esm".to_owned(),
                        local_id: 0x1102,
                    },
                    vertices: v_east,
                    triangles: t_east,
                    cover_triangles: Vec::new(),
                    door_links: Vec::new(),
                    external_links: Vec::new(),
                },
            ],
        };
        let id = "crowdwing".to_owned();
        let cell_path = dir.path().join("interiors").join(format!("{id}.json"));
        std::fs::create_dir_all(cell_path.parent().unwrap()).unwrap();
        std::fs::write(&cell_path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let manifest = serde_json::json!({
            "schema_version": mir::SCHEMA_VERSION,
            "slice": mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 1,
            },
            "raw_store": "none",
            "plugins": [],
            "archives": [],
            "cells": [],
            "interiors": [mir::InteriorEntry {
                id,
                form,
                depth: 1,
            }],
            "meshes": {},
            "textures": {},
            "mesh_info": {},
            "texture_info": {}
        });
        std::fs::write(
            dir.path().join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let mir = Mir::open(dir.path()).unwrap();

        let (inputs, map) = synthetic_interior_inputs(dir.path(), "CrowdWing", "wing0015");
        let planned = plan(
            &inputs,
            &mir,
            std::slice::from_ref(&map),
            None,
            Some(r#"{"limits":{"first_map":151}}"#),
        )
        .unwrap();

        assert_eq!(
            planned.maps.len(),
            2,
            "crowded void-separated interior must split into 2 districts"
        );
        assert_eq!(planned.maps[0].stem, "wing0015");
        assert_eq!(planned.maps[1].stem, "wing15d2");
        for (k, m) in planned.maps.iter().enumerate() {
            assert!(
                m.readability.units_per_hex <= 83.0,
                "district {k} units_per_hex {} must stay within crowding cap (<= 83)",
                m.readability.units_per_hex
            );
        }
    }

    #[test]
    fn overhead_unscripted_activators_above_hang_clearance_are_left_off_the_floor() {
        let mk = |local_id: u32, kind: &str, z: f32| mir::Reference {
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id,
            },
            editor_id: None,
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Temporary,
            base: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 0x2000 + local_id,
            },
            base_kind: Some(kind.to_owned()),
            base_editor_id: None,
            model: None,
            mesh: None,
            transform: mir::Transform {
                position: [0.0, 0.0, z],
                rotation: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            linked_ref: None,
            lock: None,
            trigger_volume: false,
            armed: None,
            primitive: None,
            count: None,
            owner: None,
        };
        let cut = map_slicer::InteriorSlice::at(1000.0); // cut_height 210, hang_clearance 160
        let lamp_high = mk(1, "ACTI", 1208.0); // bounds [1189, 1208] -> lo = +189 > 160
        let switch_wall = mk(2, "ACTI", 1110.0); // bounds [1095, 1125] -> lo = +95 <= 160
        let scripted_high = mk(3, "ACTI", 1208.0); // not in unscripted candidates
        let intercom = mk(4, "TACT", 1110.0); // not an ACTI
        let mut refs = vec![
            lamp_high.clone(),
            switch_wall.clone(),
            scripted_high.clone(),
            intercom.clone(),
        ];
        let candidates = BTreeSet::from([lamp_high.form.clone(), switch_wall.form.clone()]);
        let dropped = drop_overhead_unscripted_activators(&mut refs, &candidates, &cut, |r| {
            let z = r.transform.position[2];
            Some([z - 19.0, z])
        });
        assert_eq!(dropped, 1);
        let kept: Vec<u32> = refs.iter().map(|r| r.form.local_id).collect();
        assert_eq!(kept, vec![2, 3, 4]);
    }

    #[test]
    fn world_objects_keeps_only_scripted_or_activated_furniture() {
        // Unscripted unnamed furniture (chairs, stools): not interactive, not pinned.
        assert_eq!(
            world_object_usable("FURN", false, false, false, false, false),
            (false, false)
        );
        // Unscripted AI-package-only furniture (named by package, not quest/script):
        // stays a marker for AI packages rather than a blocking scenery object.
        assert_eq!(
            world_object_usable("FURN", false, true, false, false, false),
            (false, false)
        );
        // Quest- or script-named furniture stays interactive and pinned.
        assert_eq!(
            world_object_usable("FURN", false, true, true, false, false),
            (true, true)
        );
        // Scripted furniture (beds/couches/loungers with a base script) stays interactive and pinned.
        assert_eq!(
            world_object_usable("FURN", true, false, false, false, false),
            (true, true)
        );
        // Talking activators, terminals, activators, containers and doors are unchanged.
        assert_eq!(
            world_object_usable("TACT", false, false, false, false, false),
            (true, true)
        );
        assert_eq!(
            world_object_usable("TERM", false, false, false, false, false),
            (true, true)
        );
        assert_eq!(
            world_object_usable("CONT", false, false, false, true, false),
            (true, false)
        );
        assert_eq!(
            world_object_usable("DOOR", false, false, false, true, true),
            (true, true)
        );
    }

    #[test]
    fn coplanar_sibling_floors_of_unchosen_storey_merge_onto_same_elevation() {
        let floor = |floor_z: f32, min: [f32; 2], max: [f32; 2]| map_builder::storeys::Floor {
            floor_z,
            z_range: [floor_z, floor_z],
            area: (max[0] - min[0]) * (max[1] - min[1]),
            centre: [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5],
            min,
            max,
            triangles: 4,
            members: Vec::new(),
        };
        // Four storeys mirroring a reactor + adjacent target-range alley:
        // - storey 0 (z = 7040) has two adjacent co-planar floors separated by
        //   less than DISJOINT_MARGIN_HEXES (40 u < 140 u): a large west room
        //   ([0..1000, -13000..-12000]) and a small east alley ([1040..1300, -13000..-12500]).
        // - storey 1 (z = 7552, e0) overlaps storey 0's west room in XY, but clears
        //   the east alley.
        // - storey 2 (z = 7616, e1) clears BOTH floors of storey 0 in XY.
        // - storey 3 (z = 7808, e2) holds a door, so storeys 1, 2, 3 are chosen.
        // Both floors of storey 0 must merge onto e1 instead of splitting across e1 and e0.
        let split = map_builder::storeys::StoreySplit {
            floors: vec![
                floor(7040.0, [0.0, -13000.0], [1000.0, -12000.0]),
                floor(7040.1, [1040.0, -13000.0], [1300.0, -12500.0]),
                floor(7552.0, [0.0, -12200.0], [800.0, -10000.0]),
                floor(7616.0, [2000.0, -11000.0], [3500.0, -9000.0]),
                floor(7808.0, [0.0, -12200.0], [400.0, -11800.0]),
            ],
            connectors: Vec::new(),
            triangles: 20,
            floor_triangles: 20,
            connector_triangles: 0,
            neighbours: true,
        };
        let mut storeys = storeys_of(&split);
        let doors = [("door_top".to_owned(), [200.0, -12000.0, 7810.0])];
        let rule = world_storeys(&split, &mut storeys, &doors, 14_000.0);
        assert_eq!(rule.chosen, [1, 2, 3]);
        assert_eq!(rule.merged.len(), 2, "both co-planar floors must merge");
        assert!(
            rule.merged.iter().all(|m| m.elevation == 1),
            "both co-planar floors of storey 0 must share elevation 1: {:?}",
            rule.merged
        );
    }

    #[test]
    fn reference_elevation_prefers_walkable_elevation_on_dipped_flight() {
        let cal = foundry_render::Calibration::default();
        let proj = Projection::new(&cal).unwrap();
        let win = MapWindow::from_center([0.0, 0.0], proj.tile_units());
        let frame = map_builder::walk::Frame::new(&win, &proj).unwrap();
        let hex = frame.hex_of_source(0.0, 0.0).unwrap();

        let mut run0 = empty_run("m e0".into(), "z 7552".into(), 0);
        run0.interior = Some(map_builder::InteriorBuild::new(7552.0));
        run0.slicer_config.landmark_walkers = Some(BTreeSet::new());

        let mut run1 = empty_run("m e1".into(), "z 7616".into(), 1);
        run1.interior = Some(map_builder::InteriorBuild::new(7616.0));
        run1.slicer_config.landmark_walkers = Some(BTreeSet::from([hex]));

        let runs = vec![run0, run1];
        assert_eq!(
            interior_reference_elevation(&win, &proj, &runs, [0.0, 0.0, 7152.0]),
            1,
            "marker on a dipped stair flight must pick the elevation that walks its hex"
        );
    }

    #[test]
    fn a_scripted_patrol_asks_for_a_copy_on_each_of_its_maps() {
        let key = |id: u32| mir::FormKey::new("ways.esm", id);
        // Five points: two on map 0, one on map 2, one nowhere, one on 1.
        let links = (1..5).map(|i| (key(i).to_string(), key(i + 1))).collect();
        let ref_at: BTreeMap<String, Standing> = [(1, 0), (2, 0), (3, 2), (5, 1)]
            .into_iter()
            .map(|(i, m)| (key(i).to_string(), ((m, [i as f32, 0.0, 0.0]), true)))
            .collect();
        let maps = |ways: &PatrolWays, from: u32| -> Vec<usize> {
            let places = ways.chain(&key(from), &ref_at);
            places.into_iter().map(|(m, _)| m).collect()
        };
        let mut ways = PatrolWays {
            links,
            speaking: BTreeSet::from([key(4).to_string()]),
            waits: BTreeMap::new(),
        };
        assert_eq!(maps(&ways, 1), [0, 0, 2, 1]);
        assert!(maps(&ways, 5).is_empty(), "one map");
        ways.speaking.clear();
        assert!(maps(&ways, 1).is_empty(), "no script");
    }

    #[test]
    fn a_merchants_round_asks_for_a_copy_at_each_of_its_posts() {
        let key = |id: u32| mir::FormKey::new("ways.esm", id);
        // Three posts in a ring, on the maps 2, 0 and 1; 4 leads into it.
        let links = [(1, 2), (2, 3), (3, 1), (4, 1)];
        let links = links.map(|(a, b)| (key(a).to_string(), key(b)));
        let ref_at: BTreeMap<String, Standing> = [(1, 2), (2, 0), (3, 1), (4, 3)]
            .into_iter()
            .map(|(i, m)| (key(i).to_string(), ((m, [i as f32, 0.0, 0.0]), true)))
            .collect();
        let maps = |ways: &PatrolWays, from: u32| -> Vec<usize> {
            let posts = ways.round(&key(from), &ref_at);
            posts.into_iter().map(|(m, _)| m).collect()
        };
        let mut ways = PatrolWays {
            links: links.into_iter().collect(),
            speaking: BTreeSet::new(),
            waits: (1..5).map(|i| (key(i).to_string(), 180.0)).collect(),
        };
        assert_eq!(maps(&ways, 1), [2, 0, 1]);
        assert!(maps(&ways, 4).is_empty(), "does not come back to 4");
        ways.waits.insert(key(2).to_string(), 7.0);
        assert!(maps(&ways, 1).is_empty(), "a guard's pause");
        ways.waits.insert(key(2).to_string(), 180.0);
        ways.speaking.insert(key(3).to_string());
        assert!(maps(&ways, 1).is_empty(), "a script has its own rule");
    }

    #[test]
    fn elevated_single_level_exterior_detects_sky_decks_only() {
        let region =
            |level: Option<u8>, above_terrain: Option<f32>| map_builder::levels::LevelRegion {
                kind: map_builder::levels::RegionKind::Floor,
                level,
                chain: 0,
                triangles: 4,
                area: 1000.0,
                z_range: [5000.0, 5000.0],
                mean_z: 5000.0,
                min: [0.0, 0.0],
                max: [100.0, 100.0],
                hexes: 10,
                above_terrain,
                split: false,
            };
        let summary = |level: u8| map_builder::levels::LevelSummary {
            level,
            regions: 1,
            triangles: 4,
            area: 1000.0,
            hexes: 10,
            z_range: [5000.0, 5000.0],
        };
        let make_split = |regions: Vec<map_builder::levels::LevelRegion>, levels: Vec<u8>| {
            let mut split = map_builder::levels::LevelSplit::default();
            split.regions = regions;
            split.levels = levels.into_iter().map(summary).collect();
            split
        };
        // Elevated-only 1-level exterior (all regions above max_height 160).
        let elevated = make_split(
            vec![region(Some(0), Some(4800.0)), region(Some(0), Some(5300.0))],
            vec![0],
        );
        assert!(is_elevated_single_level(&elevated, 160.0));

        // Mixed 1-level exterior (one ground region, one raised roof): stays false.
        let mixed = make_split(
            vec![region(Some(0), Some(10.0)), region(Some(0), Some(400.0))],
            vec![0],
        );
        assert!(!is_elevated_single_level(&mixed, 160.0));

        // No terrain sample (above_terrain = None): stays false.
        let no_terrain = make_split(vec![region(Some(0), None)], vec![0]);
        assert!(!is_elevated_single_level(&no_terrain, 160.0));

        // Empty or multi-level splits: stays false (multi-level takes level_count() > 1).
        let empty = map_builder::levels::LevelSplit::default();
        assert!(!is_elevated_single_level(&empty, 160.0));
        let multi = make_split(
            vec![region(Some(0), Some(4800.0)), region(Some(1), Some(5300.0))],
            vec![0, 1],
        );
        assert!(!is_elevated_single_level(&multi, 160.0));
    }

    #[test]
    fn package_copies_go_by_base_and_script_copies_by_reference() {
        // Two references of one base; a script moves the second.
        let mut book = CopyBook::default();
        book.names("base", "moved");
        // The base's packages lead to maps 1 and 2: the moved one's copies.
        assert!(!book.for_package("base", "other", 1));
        assert!(book.for_package("base", "moved", 1));
        assert!(!book.for_package("base", "moved", 1), "one per map");
        // The script's own targets: map 1 has its copy, map 3 (where the
        // other may stand) gets one.
        assert!(!book.for_script("moved", 1));
        assert!(book.for_script("moved", 3));
        assert!(!book.for_script("moved", 3));
        // A crowd no script names: one copy per map for the whole base, the
        // first reference's.
        let given = (0..38)
            .filter(|i| book.for_package("crowd", &format!("ref{i}"), 1))
            .count();
        assert_eq!(given, 1);
        // Two references of one base, each moved by name to one map.
        assert!(book.for_script("ref1", 2));
        assert!(book.for_script("ref2", 2));
    }

    #[test]
    fn a_copy_whose_first_place_is_outside_takes_the_next_one_inside() {
        let person = |reference: &str| map_builder::CritterPlacement {
            art: 0,
            reference: reference.into(),
            name: "Somebody".into(),
            description: String::new(),
            position: [0.0, 0.0],
            yaw: 0.0,
            hit_points: 1,
            female: false,
            hidden: false,
            presence_of: None,
            with: None,
            z: None,
            dead: false,
        };
        let place = |x: f32, inside: bool| Place {
            at: [x, 0.0],
            z: Some(x),
            inside,
        };
        let at = |copies: &Copies| -> Vec<f32> {
            copies.list.iter().map(|(_, c)| c.position[0]).collect()
        };
        let mut copies = Copies::default();
        let add = |copies: &mut Copies, who: &str, dest: usize, p: Place| {
            copies.add(dest, copy_of(&person(who), "map", p), p.inside);
        };
        add(&mut copies, "a", 1, place(1.0, false));
        add(&mut copies, "a", 2, place(2.0, true));
        add(&mut copies, "b", 1, place(3.0, false));
        // Another place outside, somebody else's place, another map: nothing.
        copies.move_in("a", 1, place(10.0, false));
        copies.move_in("c", 1, place(11.0, true));
        copies.move_in("a", 3, place(12.0, true));
        assert_eq!(at(&copies), [1.0, 2.0, 3.0]);
        // The first place inside is taken, with its height; the next is not.
        copies.move_in("a", 1, place(13.0, true));
        copies.move_in("a", 1, place(14.0, true));
        assert_eq!(copies.list[0].1.z, Some(13.0));
        // A copy whose first place is inside keeps it.
        copies.move_in("a", 2, place(15.0, true));
        // One with no place inside stays outside, for the map stage to report.
        assert_eq!(at(&copies), [13.0, 2.0, 3.0]);
    }

    #[test]
    fn people_beyond_every_window_go_to_the_nearest_ones_edge() {
        let window = |x_west: f32| MapWindow {
            x_west,
            y_north: 7000.0,
            size: 14_000.0,
        };
        let person = |id: u32, x: f32, off: bool| {
            let mut r = placed(id, "NPC_", [x, 0.0, 0.0]);
            r.flags.initially_disabled = off;
            r
        };
        let cell = |id: u32, references: Vec<mir::Reference>| CellDoc {
            schema_version: 1,
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: id,
            },
            editor_id: None,
            name: None,
            location: CellLocation::Interior,
            flags: 0,
            water_height: None,
            land: None,
            references,
            navmeshes: Vec::new(),
        };
        // The windows end at 14,000 and begin again at 18,000. Every map
        // carries the worldspace's persistent cell.
        let cells = vec![cell(
            1,
            vec![
                person(1, 14_700.0, false),
                person(2, 17_300.0, true),
                person(3, 14_300.0, true),
                person(4, 13_000.0, false),
                person(5, 16_000.0, false),
                person(6, 14_140.0, false),
                placed(7, "STAT", [14_100.0, 0.0, 0.0]),
            ],
        )];
        let view = |x_west: f32, takes: bool| edge::View {
            window: window(x_west),
            units_per_hex: 70.0,
            cells: &cells,
            takes,
        };
        let key = |id: u32| placed(id, "NPC_", [0.0; 3]).form.to_string();
        let reasons = BTreeMap::from([
            (key(2), BTreeSet::from([mir::RefReason::Script])),
            (key(3), BTreeSet::from([mir::RefReason::Condition])),
        ]);
        let ids = |list: &[edge::Beyond]| -> Vec<u32> {
            list.iter().map(|b| b.reference.form.local_id).collect()
        };
        let choice = edge::choose(&[view(0.0, true), view(18_000.0, true)], &reasons);
        // The nearest first; a condition on 3 never switches 3 on; 4 is in
        // the window; 5 is further off than twenty hexes from both.
        assert_eq!(ids(&choice.maps[0]), [6, 1]);
        assert_eq!(ids(&choice.maps[1]), [2]);
        assert_eq!(choice.never, [vec![key(3)], vec![]]);
        let one = &choice.maps[0][1];
        assert_eq!(one.at, [14_700.0, 0.0]);
        assert_eq!(one.reference.transform.position, [13_895.0, 0.0, 0.0]);
        assert!((one.hexes - 10.0).abs() < 1e-6);
        // A map that takes nobody still has its own people.
        let shut = edge::choose(&[view(0.0, false), view(18_000.0, true)], &reasons);
        assert_eq!(ids(&shut.maps[0]), Vec::<u32>::new());
        assert_eq!(ids(&shut.maps[1]), [2]);
    }

    /// The hexes of rows 100 and 101, a corridor; and one arrival moved
    /// twenty hexes along it.
    fn corridor(rows: std::ops::Range<usize>) -> Vec<bool> {
        (0..40_000).map(|hex| rows.contains(&(hex / 200))).collect()
    }

    fn volume(hex: i32, radius: u32, z: f32) -> (crate::placements::TriggerSpot, mir::Reference) {
        let mut reference = placed(1, "ACTI", [0.0, 0.0, z]);
        reference.trigger_volume = true;
        reference.primitive = Some(mir::PrimitiveDoc {
            bounds: [100.0, 100.0, 50.0],
            shape: mir::PrimitiveShape::Box,
        });
        let spot = crate::placements::TriggerSpot {
            reference: reference.form.to_string(),
            elevation: 0,
            hex,
            shape: Some("box".to_owned()),
            radius: Some(radius),
            sides: None,
            outside: Vec::new(),
            passed: Vec::new(),
            storeys: Vec::new(),
        };
        (spot, reference)
    }

    #[test]
    fn an_arrival_passes_what_the_source_leads_it_through() {
        let landing = arrivals::Landing {
            elevation: 0,
            hex: 20_120,
            source: 20_100,
            at: [0.0, 0.0, 0.0],
        };
        let narrow = corridor(100..102);
        let wide = corridor(60..140);
        let goes = |open: &[bool], landing: &arrivals::Landing, hex: i32, radius: u32, z: f32| {
            let (spot, reference) = volume(hex, radius, z);
            arrivals::passed(open, landing, &spot, &reference)
        };
        // It holds the source's arrival, whatever the ground.
        assert!(goes(&corridor(0..0), &landing, 20_100, 2, 50.0));
        // Far above his head, or he stands in it here too: no.
        assert!(!goes(&narrow, &landing, 20_100, 2, 900.0));
        assert!(!goes(&narrow, &landing, 20_110, 30, 50.0));
        // Across the corridor: through it. On open ground there is a way
        // round.
        assert!(goes(&narrow, &landing, 20_110, 3, 50.0));
        assert!(!goes(&wide, &landing, 20_110, 3, 50.0));
        // Without ground to walk on nobody goes through anything.
        assert!(!goes(&corridor(0..10), &landing, 20_110, 3, 50.0));
        // Hardly moved: he walks through what is there himself.
        let near = arrivals::Landing {
            hex: 20_103,
            ..landing
        };
        assert!(!goes(&narrow, &near, 20_099, 1, 50.0));
    }

    /// A trigger box whose centre no window holds counts on the map it covers
    /// the most of, with that part; one inside a window, a sphere, one that
    /// reaches nothing, and one at a map that takes nobody do not.
    #[test]
    fn a_box_that_reaches_into_a_window_counts_there() {
        let projection =
            foundry_render::Projection::new(&foundry_render::Calibration::default()).unwrap();
        let mid = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let half = f64::from(mid.size) as f32 / 2.0;
        let volume = |id: u32, x: f32, wide: f32, shape: mir::PrimitiveShape| {
            let mut r = placed(id, "ACTI", [x, 0.0, 0.0]);
            r.trigger_volume = true;
            r.primitive = Some(mir::PrimitiveDoc {
                bounds: [wide, 500.0, 500.0],
                shape,
            });
            r
        };
        let square = mir::PrimitiveShape::Box;
        // The windows abut at a gap of 1,000: 1 lies nearer the left one.
        let cells = vec![CellDoc {
            schema_version: 1,
            form: mir::FormKey {
                plugin: "test.esm".to_owned(),
                local_id: 1,
            },
            editor_id: None,
            name: None,
            location: CellLocation::Interior,
            flags: 0,
            water_height: None,
            land: None,
            references: vec![
                volume(1, half + 400.0, 1_500.0, square),
                volume(2, half - 100.0, 1_500.0, square),
                volume(3, half + 500.0, 300.0, square),
                volume(4, half + 400.0, 1_500.0, mir::PrimitiveShape::Sphere),
            ],
            navmeshes: Vec::new(),
        }];
        let view = |x: f32, takes: bool| {
            let window = mir::MapWindow::from_center([x, 0.0], projection.tile_units());
            let frame = map_builder::walk::Frame::new(&window, &projection).unwrap();
            let view = edge::View {
                window,
                units_per_hex: 70.0,
                cells: &cells,
                takes,
            };
            (view, frame)
        };
        let far = 2.0 * half + 1_000.0;
        let both = boxes::reaching(&[view(0.0, true), view(far, true)]);
        assert_eq!((both[0].len(), both[1].len()), (1, 0));
        let spot = &both[0][0].spot;
        assert!(spot.reference.ends_with("000001"));
        // The box's own sides, and a disc that holds the part on the map.
        let sides = spot.sides.unwrap();
        assert!(sides.covers(spot.hex));
        let frame = view(0.0, true).1;
        let hex = |x: f64, y: f64| frame.hex_of_source(x, y).unwrap();
        let inside = hex(f64::from(half) - 900.0, 0.0);
        assert!(sides.covers(inside));
        let reach = vault_formats::HexGrid::lattice_distance(spot.hex, inside).unwrap();
        assert!(reach <= spot.radius.unwrap() as i32);
        assert!(!sides.covers(hex(f64::from(half) - 1_500.0, 0.0)));
        assert!(!sides.covers(hex(f64::from(half) - 900.0, 900.0)));
        // A map that takes nothing from outside leaves it to the other.
        let shut = boxes::reaching(&[view(0.0, false), view(far, true)]);
        assert_eq!((shut[0].len(), shut[1].len()), (0, 1));
    }

    #[test]
    fn a_reference_stands_on_the_map_whose_window_holds_it() {
        // Two windows side by side; both maps carry the persistent cell.
        assert!(in_window([0.0, 100.0], 100.0, [50.0, 50.0]));
        assert!(!in_window([0.0, 100.0], 100.0, [150.0, 50.0]));
        assert!(!in_window([0.0, 100.0], 100.0, [50.0, 150.0]));
        assert!(!in_window([0.0, 100.0], 100.0, [50.0, -1.0]));
        let mut known = BTreeMap::new();
        let at = [150.0, 50.0, 0.0];
        keep_standing(&mut known, "a".into(), (0, at), false);
        keep_standing(&mut known, "a".into(), (1, at), true);
        keep_standing(&mut known, "a".into(), (2, at), true);
        assert_eq!(known["a"].0.0, 1, "the first window that holds it");
        keep_standing(&mut known, "b".into(), (3, at), false);
        keep_standing(&mut known, "b".into(), (4, at), false);
        assert_eq!(known["b"].0.0, 3, "in no window: the first that carries it");
    }

    #[test]
    fn parallel_map_planning_matches_serial_for_any_job_count() {
        let dir = tempfile::tempdir().unwrap();
        let mir =
            write_synthetic_interior_mir(dir.path(), "TestHall", 1_000.0, 1_000.0, &[0.0, 160.0]);
        let (base_inputs, first_map) = synthetic_interior_inputs(dir.path(), "TestHall", "hall1");
        let maps: Vec<LayerMap> = (1..=6)
            .map(|n| {
                let mut m = first_map.clone();
                m.slice.map = Some(format!("hall{n}"));
                m.slice.name = format!("hall{n}");
                m
            })
            .collect();
        let world = Some(r#"{"limits":{"first_map":151}}"#);
        let run_with = |jobs: usize| {
            let mut inp = base_inputs.clone();
            inp.jobs = jobs;
            let p = plan(&inp, &mir, &maps, None, world).unwrap();
            let summary: Vec<(String, usize, Option<u8>, Vec<usize>)> = p
                .maps
                .iter()
                .map(|m| {
                    (
                        m.stem.clone(),
                        m.runs.len(),
                        m.entrance_elevation,
                        m.runs.iter().map(|r| r.open.walkers).collect(),
                    )
                })
                .collect();
            let stairs: Vec<(usize, u8, usize, u8)> = p
                .stairs
                .iter()
                .map(|s| {
                    (
                        s.ends[0].map,
                        s.ends[0].elevation,
                        s.ends[1].map,
                        s.ends[1].elevation,
                    )
                })
                .collect();
            (summary, stairs, p.taken_stems, p.extra_map_budget)
        };
        let serial = run_with(1);
        for jobs in [2, 4, 8] {
            assert_eq!(run_with(jobs), serial, "jobs={jobs} diverged from serial");
        }
    }
}
