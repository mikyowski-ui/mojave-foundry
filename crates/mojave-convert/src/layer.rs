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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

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

/// Bumped whenever a layer's output for the same inputs would change.
const LAYER_VERSION: &str = "layer-39";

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
/// with one cell of margin, and its interiors): what the critter stage
/// renders above the minimal level.
pub fn actor_ids(inputs: &Inputs, mir: &Mir) -> Result<Vec<String>, ConvertError> {
    let Some(layer) = inputs.layer_spec() else {
        return Ok(Vec::new());
    };
    let maps = layer.resolve(inputs, mir)?;
    let mut ids = BTreeSet::new();
    let mut take = |references: &[mir::Reference]| {
        for r in references {
            if matches!(
                r.base_kind.as_deref(),
                Some("NPC_" | "CREA" | "LVLN" | "LVLC")
            ) && let Some(id) = &r.base_editor_id
            {
                ids.insert(id.clone());
            }
        }
    };
    for map in &maps {
        if let Some(id) = &map.slice.interior {
            if let Some(doc) = mir.interior(id).map_err(stage)? {
                take(&doc.references);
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
                    take(&doc.references);
                }
            }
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
    map::apply_enable_groups(inputs, mir, &mut scene)?;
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

fn plan_interior(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let mut local_stairs = Vec::new();
    let Some(run) =
        plan_interior_inner(inputs, mir, first_map, &mut local_stairs, plan, true, None)?
    else {
        // Auto-split already populated `plan.maps` and `plan.stairs`.
        return Ok(());
    };
    plan.maps.push(run.0);
    plan.stairs.extend(local_stairs);
    Ok(())
}

fn plan_interior_with(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    stairs: &mut Vec<map_builder::StairLink>,
    plan: &mut Plan,
    district: Option<&InteriorDistrictInput<'_>>,
) -> Result<(MapRun, InteriorLayout), ConvertError> {
    plan_interior_inner(inputs, mir, first_map, stairs, plan, false, district)?
        .ok_or_else(|| stage("plan_interior_with with allow_refit=false must return a run"))
}

fn plan_interior_inner(
    inputs: &Inputs,
    mir: &Mir,
    first_map: usize,
    stairs: &mut Vec<map_builder::StairLink>,
    plan: &mut Plan,
    allow_refit: bool,
    district: Option<&InteriorDistrictInput<'_>>,
) -> Result<Option<(MapRun, InteriorLayout)>, ConvertError> {
    let world = plan.world;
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
    map::apply_enable_groups(inputs, mir, &mut scene)?;
    let stem = slice.map_stem();
    let frame = map_builder::walk::Frame::new(&scene.window, &scene.projection).map_err(stage)?;
    let base_build = scene
        .build_options
        .interior
        .clone()
        .expect("an interior scene builds an interior");
    let mut options = scene.build_options.clone();
    options.interior = None;
    let builder_cells = scene.cells.clone();
    let room_floor = scene.interior.as_ref().map_or(0.0, |i| i.floor_z);
    let all_references: Vec<mir::Reference> = match district {
        Some(InteriorDistrictInput {
            layout: InteriorDistrictLayout::Shared(l),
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
        builder_cells: builder_cells.clone(),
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
    };

    let auto = slice.storeys.as_deref() == Some("auto");
    let split_options = map_builder::storeys::SplitOptions {
        below: base_build.below,
        above: base_build.above,
        floor_edge_connectors: world,
        ..map_builder::storeys::SplitOptions::default()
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
                            match try_plan_auto_interior_districts(
                                inputs,
                                mir,
                                first_map,
                                plan,
                                &fit0,
                                current_units,
                                cap,
                            )? {
                                Some(()) => return Ok(None),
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
                        let (mut run, layout) =
                            plan_interior_with(&fitted, mir, first_map, stairs, plan, None)?;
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
                        return Ok(Some((run, layout)));
                    }
                }
            }
        }
    }
    let mut lines = Vec::new();
    if world_usable > 0 {
        lines.push(format!(
            "usable references (a whole-world layer): {world_usable} objects whatever the declutter table says"
        ));
    }
    if let Some(rule) = &world_rule {
        lines.extend(rule.lines.iter().cloned());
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
                    if merged_count == 0 {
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
    if chosen.len() < 2 {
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
        let layout = InteriorLayout {
            split,
            storeys,
            world_rule,
            chosen,
            all_references,
        };
        return Ok(Some((make(stem, vec![run], lines, None, None), layout)));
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
        Some(_) => &all_references,
        None => &scene.references,
    };
    let entrance_door = map::first_door(door_refs);
    let entrance_elevation = entrance_door
        .and_then(|d| door_storey(d).or_else(|| nearest(d.transform.position[2])))
        .unwrap_or(0);
    let door_elevation: BTreeMap<String, usize> = door_refs
        .iter()
        .filter(|r| r.teleport.is_some())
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
            build.entrance_near = base_build.entrance_near;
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
            .filter(|(s, _)| world_rule.is_none() || chosen.contains(s))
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
    if world {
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
    };
    Ok(Some((
        make(stem, runs, lines, Some(entrance_elevation as u8), None),
        layout,
    )))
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
    Ok(n)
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
        let door_floor_set: BTreeSet<usize> = door_floors.values().copied().collect();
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
        lines,
    }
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
            for map in maps {
                plan_one(inputs, mir, maps, map, &mut plan)?;
            }
        }
    }
    let has_hubs = !plan.hubs.is_empty();
    {
        let _t = crate::timings::span("backdrop and routes");
        apply_backdrop(&mut plan, mir)?;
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
fn apply_backdrop(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    let mut activation: Option<BTreeSet<mir::FormKey>> = None;
    for map in &mut plan.maps {
        map.backdrop = map.inputs.backdrop()?;
        let activation =
            activation.get_or_insert_with(|| crate::backdrop_stage::activation_named(mir));
        let Some(settings) = map.backdrop.clone() else {
            // Target A: the same use and talk flags (contracts 12.4,
            // "Interaction", item 2), and nothing else of Target B.
            map.build_options.interaction = Some(crate::backdrop_stage::prototype_flags(
                mir,
                &map.references,
                activation,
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
        )?;
        map.build_options.interactive = all;
        map.build_options.interaction = Some(map_builder::Interaction {
            usable,
            talk: BTreeSet::new(),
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
    let Some((runs, stairs, dropped)) = finish_interior_districts(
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
                if let Some((runs, stairs, dropped)) = finish_interior_districts(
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

type FinishedInteriorDistricts = (Vec<MapRun>, Vec<map_builder::StairLink>, Vec<String>);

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
        let (mut run, _) = plan_interior_with(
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
        Ok(Some((built_runs, wing_stairs, Vec::new())))
    } else {
        let (stairs, dropped) = d::assign_stairs(whole_stairs, &split.split, first, &indices);
        Ok(Some((built_runs, stairs, dropped)))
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
                // (`crate::logic_only`): their hexes, no art.
                crate::logic_only::slice_run(
                    &assets,
                    &run.references,
                    &map.build_options.interactive,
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
    for map in &mut plan.maps {
        // Target B and rendered whole-world maps place creatures too
        // (contracts 12.4, "Creatures"): every creature reference with a
        // rendered set, as a fighter. `--logic-only` keeps plain critters.
        let mut creatures = BTreeMap::new();
        let sink =
            (map.backdrop.is_some() || (plan.world && !logic_only)).then_some(map::CreatureSink {
                mir: &mir,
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
        map.people_skipped = skipped;
    }
    // Hidden copies of named actors on the maps their packages lead to.
    let presence_notes = if layer.presence_copies {
        add_presence_copies(
            inputs,
            &mir,
            &mut plan,
            &mut sets,
            &mut critter_art,
            layer.world.is_some(),
        )?
    } else {
        Vec::new()
    };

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
        let built = crate::catalogue::build(&crate::catalogue::CatalogueInput {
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
                options.arrival_markers = arrival_markers(map, &player_destinations);
            }
            if let Some(interaction) = options.interaction.as_mut() {
                interaction.talk = crate::backdrop_stage::talkers(&mir, &map.critters)?;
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
        map_builder::build_layer(&map_builder::LayerInput {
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
            // A marker's place on a built map: its elevation, and the
            // walkable hex nearest it inside the engine's view border.
            let mut places: BTreeMap<(String, String), (i32, i32)> = BTreeMap::new();
            for (stem, marker) in crate::world::entrance_markers(plan_text) {
                let Some(m) = plan.maps.iter().position(|m| m.stem == stem) else {
                    continue;
                };
                let map = &plan.maps[m];
                let Some(r) = map.references.iter().find(|r| r.form.to_string() == marker) else {
                    continue;
                };
                let e = marker_elevation(map, r);
                let Ok(frame) = map_builder::walk::Frame::new(&map.window, &map.projection) else {
                    continue;
                };
                let [x, y, _] = r.transform.position;
                let Some(centre) = frame.hex_of_source(f64::from(x), f64::from(y)) else {
                    continue;
                };
                let Some(walkable) = built
                    .maps
                    .get(m)
                    .and_then(|b| b.walkable.get(usize::from(e)))
                else {
                    continue;
                };
                let found = (0..=12).find_map(|radius| {
                    map_builder::exits::hexes_around(centre, radius, true)
                        .into_iter()
                        .filter(|h| {
                            walkable.get(*h as usize).copied().unwrap_or(false)
                                && map_builder::inside_view_border(*h)
                        })
                        .min()
                });
                if let Some(h) = found {
                    places.insert((stem, marker), (i32::from(e), h));
                }
            }
            let marker_hex = |stem: &str, marker: &str| {
                places.get(&(stem.to_owned(), marker.to_owned())).copied()
            };
            let done =
                crate::world::finish(inputs, plan_text, &mut built, &marker_hex, &world_hubs)?;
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
                map.district.as_ref().map(|d| {
                    map.references
                        .iter()
                        .filter(|r| {
                            let [x, y, _] = r.transform.position;
                            d.split.owner_of([f64::from(x), f64::from(y)]) == Some(d.index)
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
                    // A script holder placed as an object is no trigger.
                    stage.triggers = crate::placements::trigger_spots(references, &frame, |r| {
                        trigger_elevation(map, &built_map.walkable, &frame, r)
                    })
                    .into_iter()
                    .filter(|t| !placed.contains(t.reference.as_str()))
                    .collect();
                    stage.positions =
                        crate::placements::marker_spots(references, &placed, &frame, |r| {
                            marker_elevation(map, r)
                        });
                    marker_nudge_notes[m] = nudge_rescaled_markers(
                        map.readability.units_per_hex,
                        &mut stage.positions,
                        references,
                        &built_map.walkable,
                        &built_map.objects,
                        &stage.exits,
                        &frame,
                        &referenced_keys,
                        &linked_targets,
                        &grouped_refs,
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
                            let want_elev = marker_elevation(map, r);
                            if let Some((elev, hex)) = snap_out_of_window_marker_hex(
                                &frame,
                                &built_map.walkable,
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
                }
                stage.interior = map.interior.is_some();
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
}

/// Chooses the elevation a trigger volume fires on: among elevations where at
/// least one hex inside the trigger's footprint is walkable (so a trigger
/// never lands on an elevation where nothing can walk into it), the one whose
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
            (!a.walkable_in_radius)
                .cmp(&(!b.walkable_in_radius))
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
/// `InteriorBuild::above`.
fn trigger_elevation(
    map: &MapRun,
    walkable: &[Vec<bool>],
    frame: &map_builder::walk::Frame,
    reference: &mir::Reference,
) -> u8 {
    if map.runs.len() <= 1 {
        return map.runs.first().map_or(0, |r| r.elevation);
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
    let bands: Vec<TriggerBand> = map
        .runs
        .iter()
        .map(|run| {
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
            let holds_ref =
                run.elevation > 0 && run.references.iter().any(|r| r.form == reference.form);
            TriggerBand {
                elevation: run.elevation,
                span,
                floor_z,
                holds_ref,
                walkable_in_radius,
                walkable_at_center,
            }
        })
        .collect();
    pick_trigger_elevation(&bands, z, half_z)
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

fn add_presence_copies(
    inputs: &Inputs,
    mir: &Mir,
    plan: &mut Plan,
    sets: &mut BTreeMap<String, usize>,
    critter_art: &mut Vec<map_builder::CritterArt>,
    world: bool,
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
    // Where a location can be found: a reference's map and position, a
    // cell's map.
    let district_owns_ref = |map: &MapRun, r: &mir::Reference| -> bool {
        match &map.district {
            Some(d) => {
                let [x, y, _] = r.transform.position;
                d.split.owner_of([f64::from(x), f64::from(y)]) == Some(d.index)
            }
            None => true,
        }
    };
    let mut ref_at: BTreeMap<String, Standing> = BTreeMap::new();
    let mut cell_at: BTreeMap<String, usize> = BTreeMap::new();
    for (m, map) in plan.maps.iter().enumerate() {
        for cell in &map.cells {
            cell_at.entry(cell.form.to_string()).or_insert(m);
            for r in &cell.references {
                let r_key = r.form.to_string();
                // A hub's references are on the pocket owning their level;
                // a district's references are on the district owning their XY.
                if let Some(h) = &map.hub
                    && !h.owns(&r_key)
                {
                    continue;
                }
                if !district_owns_ref(map, r) {
                    continue;
                }
                let inside = standing_inside(map, r);
                keep_standing(&mut ref_at, r_key, (m, r.transform.position), inside);
            }
        }
    }
    let ref_at: BTreeMap<String, (usize, [f32; 3])> =
        ref_at.into_iter().map(|(k, (at, _))| (k, at)).collect();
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
                .filter(|c| copied(c))
                .filter_map(|c| base_of(m, &c.reference))
                .collect()
        })
        .collect();
    let mut packages: BTreeMap<String, Option<mir::PackageRow>> = BTreeMap::new();
    let mut additions: Vec<(usize, map_builder::CritterPlacement)> = Vec::new();
    let mut wanted: BTreeSet<(String, usize)> = BTreeSet::new();
    // What the packages of the named actors came to, for the report:
    // actors, locations by stored type, and what became of those on a
    // reference or a cell.
    let mut actors = 0usize;
    let mut kinds: BTreeMap<i32, usize> = BTreeMap::new();
    let (mut elsewhere, mut here, mut unknown) = (0usize, 0usize, 0usize);
    for m in 0..plan.maps.len() {
        for critter in plan.maps[m].critters.iter().filter(|c| copied(c)) {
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
                        0 | 6 => ref_at
                            .get(&form)
                            .map(|(dest, at)| (*dest, [at[0], at[1]], Some(at[2]))),
                        1 => {
                            let stays_here = plan.maps[m]
                                .cells
                                .iter()
                                .any(|c| c.form.to_string() == form);
                            if stays_here {
                                Some((m, critter.position, critter.z))
                            } else {
                                cell_at.get(&form).map(|dest| (*dest, centre(*dest), None))
                            }
                        }
                        _ => None,
                    };
                    let Some((dest, at, z)) = target else {
                        unknown += 1;
                        continue;
                    };
                    if dest == m {
                        here += 1;
                        continue;
                    }
                    elsewhere += 1;
                    if present[dest].contains(&base) || !wanted.insert((base.clone(), dest)) {
                        continue;
                    }
                    let mut copy = critter.clone();
                    copy.reference = format!("{}@{}", critter.reference, plan.maps[dest].stem);
                    copy.position = at;
                    copy.z = z;
                    copy.hidden = true;
                    copy.presence_of = Some(critter.reference.clone());
                    additions.push((dest, copy));
                }
            }
            present[m].insert(base);
        }
    }
    // Actors whose own cell no map builds: the MIR's other cells.
    let mut away: Vec<CellDoc> = Vec::new();
    let interiors: Vec<mir::FormKey> = mir.interiors().map(|e| e.form.clone()).collect();
    for form in interiors {
        if !cell_at.contains_key(&form.to_string())
            && let Some(doc) = mir.interior_by_form(&form).map_err(stage)?
        {
            away.push(doc);
        }
    }
    let exteriors: Vec<mir::CellKey> = mir.cells().collect();
    for key in exteriors {
        if let Some(doc) = mir.cell(&key.worldspace, key.x, key.y).map_err(stage)?
            && !cell_at.contains_key(&doc.form.to_string())
        {
            away.push(doc);
        }
    }
    away.sort_by_key(|c| c.form.to_string());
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
            let mut dests: BTreeMap<usize, ([f32; 2], Option<f32>)> = BTreeMap::new();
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
                        0 | 6 => ref_at
                            .get(&form)
                            .map(|(dest, at)| (*dest, [at[0], at[1]], Some(at[2]))),
                        1 => cell_at.get(&form).map(|dest| (*dest, centre(*dest), None)),
                        _ => None,
                    });
                    if let Some((dest, at, z)) = target {
                        dests.entry(dest).or_insert((at, z));
                    }
                }
            }
            let mut copied = false;
            for (dest, (at, z)) in dests {
                if !wanted.insert((base.clone(), dest)) {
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
                let Some(mut copy) = people.into_iter().next() else {
                    continue;
                };
                copy.reference = format!("{}@{}", reference.form, plan.maps[dest].stem);
                copy.position = at;
                copy.z = z;
                copy.hidden = true;
                copy.presence_of = Some(reference.form.to_string());
                additions.push((dest, copy));
                homeless += 1;
                copied = true;
            }
            homeless_actors += usize::from(copied);
        }
    }
    // Whole-world layers: scripts also relocate named actors across maps via
    // `<ActorRef>.MoveTo <MarkerRef>` or `<ActorRef>.AddScriptPackage <Pkg>`.
    let mut script_copies = 0usize;
    if world {
        let mut ref_by_edid: BTreeMap<String, Standing> = BTreeMap::new();
        for (m, map) in plan.maps.iter().enumerate() {
            for cell in &map.cells {
                for r in &cell.references {
                    if let Some(h) = &map.hub
                        && !h.owns(&r.form.to_string())
                    {
                        continue;
                    }
                    if !district_owns_ref(map, r) {
                        continue;
                    }
                    if let Some(edid) = r.editor_id.as_deref() {
                        let inside = standing_inside(map, r);
                        let at = (m, r.transform.position);
                        keep_standing(&mut ref_by_edid, edid.to_ascii_lowercase(), at, inside);
                    }
                }
            }
        }
        let ref_by_edid: BTreeMap<String, (usize, [f32; 3])> = ref_by_edid
            .into_iter()
            .map(|(k, (at, _))| (k, at))
            .collect();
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
        let mut all_sources: Vec<String> = Vec::new();
        if let Ok(scripts) = records.scripts() {
            for s in scripts {
                if let Some(src) = s.source {
                    all_sources.push(src);
                }
            }
        }
        if let Ok(embedded) = records.embedded_scripts() {
            for (_, _, src) in embedded {
                all_sources.push(src);
            }
        }
        for src in &all_sources {
            for (actor_key, mv) in script_actor_moves(src) {
                let Some((m, base, critter)) = actor_by_edid.get(&actor_key) else {
                    continue;
                };
                let targets: Vec<(usize, [f32; 2], Option<f32>)> = match mv {
                    ScriptMove::MoveTo(tkey) => ref_by_edid
                        .get(&tkey)
                        .map(|(dest, at)| vec![(*dest, [at[0], at[1]], Some(at[2]))])
                        .unwrap_or_default(),
                    ScriptMove::AddPackage(pkey) => pkg_by_edid
                        .get(&pkey)
                        .map(|row| {
                            [&row.location, &row.location2]
                                .into_iter()
                                .flatten()
                                .filter_map(|loc| {
                                    let form = loc.form.as_ref()?.to_string();
                                    match loc.location_type {
                                        0 => ref_at
                                            .get(&form)
                                            .map(|(dest, at)| (*dest, [at[0], at[1]], Some(at[2]))),
                                        1 => {
                                            let stays_here = plan.maps[*m]
                                                .cells
                                                .iter()
                                                .any(|c| c.form.to_string() == form);
                                            if stays_here {
                                                Some((*m, critter.position, critter.z))
                                            } else {
                                                cell_at
                                                    .get(&form)
                                                    .map(|dest| (*dest, centre(*dest), None))
                                            }
                                        }
                                        _ => None,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                };
                for (dest, at, z) in targets {
                    if dest == *m
                        || present[dest].contains(base)
                        || !wanted.insert((base.clone(), dest))
                    {
                        continue;
                    }
                    let mut copy = critter.clone();
                    copy.reference = format!("{}@{}", critter.reference, plan.maps[dest].stem);
                    copy.position = at;
                    copy.z = z;
                    copy.hidden = true;
                    copy.presence_of = Some(critter.reference.clone());
                    additions.push((dest, copy));
                    script_copies += 1;
                }
            }
        }
    }
    let count = additions.len();
    for (dest, copy) in additions {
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
    Ok(notes)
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

/// Nudges active cell markers off blocked/occupied hexes or marker-to-marker
/// collisions on maps rescaled above the default 70 units per hex.
///
/// Maps built at `<= 70.0` units per hex are never touched so default-scale
/// maps and byte-identity baselines remain unchanged. Markers are processed in
/// ascending reference-id order (the order `placements::marker_spots` yields);
/// any marker whose projected hex is unwalkable, holds an exit grid or a
/// non-hidden non-item placed object, or was already claimed by an earlier
/// marker moves to the nearest free walkable hex on the same elevation.
#[allow(clippy::too_many_arguments)]
fn nudge_rescaled_markers(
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
) -> Vec<String> {
    const DEFAULT_UNITS_PER_HEX: f64 = 70.0;
    const HEXES: usize = 40_000;
    if units_per_hex <= DEFAULT_UNITS_PER_HEX + 1e-6 || walkable.is_empty() {
        return Vec::new();
    }

    let by_ref: BTreeMap<String, &mir::Reference> =
        references.iter().map(|r| (r.form.to_string(), r)).collect();

    let mut occupied_static: Vec<Vec<bool>> = vec![vec![false; HEXES]; walkable.len()];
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

    let mut claimed: Vec<BTreeMap<i32, String>> = vec![BTreeMap::new(); walkable.len()];
    let mut notes: Vec<String> = Vec::new();

    for spot in positions.iter_mut() {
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
        let is_relevant = r.linked_ref.is_some()
            || linked_targets.contains(&spot.reference)
            || referenced_keys.contains(&spot.reference);
        if !is_relevant {
            continue;
        }
        let e = spot.elevation as usize;
        let Some(walk) = walkable.get(e) else {
            continue;
        };
        let occ = &occupied_static[e];
        let from = spot.hex;
        let is_free = |h: i32, claimed_e: &BTreeMap<i32, String>| -> bool {
            (0..HEXES as i32).contains(&h)
                && walk.get(h as usize).copied().unwrap_or(false)
                && !occ[h as usize]
                && !claimed_e.contains_key(&h)
        };
        if is_free(from, &claimed[e]) {
            claimed[e].insert(from, spot.reference.clone());
            continue;
        }
        let reason = if let Some(prev) = claimed[e].get(&from) {
            format!("collides with {prev}")
        } else {
            "blocked hex".to_owned()
        };
        let target_xy = [
            f64::from(r.transform.position[0]),
            f64::from(r.transform.position[1]),
        ];
        if let Some((to, steps)) =
            find_nearest_free_marker_hex(from, walk, occ, &claimed[e], frame, target_xy)
        {
            spot.hex = to;
            claimed[e].insert(to, spot.reference.clone());
            let label = match &r.editor_id {
                Some(eid) if !eid.is_empty() => format!("{} ({eid})", spot.reference),
                _ => spot.reference.clone(),
            };
            notes.push(format!(
                "marker {label} on elevation {e}: hex {from} -> {to} ({reason}, {steps} step(s))"
            ));
        }
    }
    notes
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

fn find_nearest_free_marker_hex(
    from: i32,
    walk: &[bool],
    occ: &[bool],
    claimed: &BTreeMap<i32, String>,
    frame: &map_builder::walk::Frame,
    target_xy: [f64; 2],
) -> Option<(i32, u32)> {
    const HEXES: usize = 40_000;
    if !(0..HEXES as i32).contains(&from) {
        return None;
    }
    let is_free = |h: i32| -> bool {
        (0..HEXES as i32).contains(&h)
            && walk.get(h as usize).copied().unwrap_or(false)
            && !occ[h as usize]
            && !claimed.contains_key(&h)
    };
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
            primitive: None,
        }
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
            },
            TriggerBand {
                elevation: 1,
                span: Some([7960.0, 8210.0]),
                floor_z: Some(8000.0),
                holds_ref: false,
                walkable_in_radius: true,
                walkable_at_center: true,
            },
            TriggerBand {
                elevation: 2,
                span: Some([8216.0, 8466.0]),
                floor_z: Some(8256.0),
                holds_ref: false,
                walkable_in_radius: false,
                walkable_at_center: false,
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
            },
            TriggerBand {
                elevation: 1,
                span: Some([216.0, 466.0]),
                floor_z: Some(256.0),
                holds_ref: false,
                walkable_in_radius: true,
                walkable_at_center: true,
            },
        ];
        assert_eq!(pick_trigger_elevation(&stacked, 60.0, 40.0), 0);
        assert_eq!(pick_trigger_elevation(&stacked, 320.0, 40.0), 1);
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
            let notes = nudge_rescaled_markers(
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
            );
            assert!(notes.is_empty(), "scale {scale} must not nudge markers");
            assert_eq!(spots, base_spots);
        }

        // At 120 u/hex (> 70), colliding MarkerB skips critter_hex and exit_hex
        // and lands on free_nbr; MarkerBlocked moves 1 step onto blocked_room_hex.
        let mut spots = base_spots;
        let notes = nudge_rescaled_markers(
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
        );
        assert_eq!(spots[0].hex, center);
        assert_eq!(spots[1].hex, free_nbr);
        assert_eq!(spots[2].hex, blocked_room_hex);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("collides with test.esm:000010"));
        assert!(notes[1].contains("blocked hex, 1 step(s)"));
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
}
