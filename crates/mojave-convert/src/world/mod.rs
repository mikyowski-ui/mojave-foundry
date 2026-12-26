//! `mojave-convert world`: the whole-world partitioner. One layer per game,
//! with no hand-written layer file: every map marker of the main
//! worldspace, every enclosed worldspace and every interior cluster gets a
//! place in `data/maps.txt` and, where it can be reached, an `[Area NN]` of
//! `data/city.txt` at its true place on the world map.
//!
//! # Facts
//!
//! One pass over the master plugin (`crate::audit_story::load`), the door
//! graph the storyline audit computes
//! (`crate::audit_story::world::door_graph`: interior cells joined into
//! clusters by teleport doors between interiors, each cluster's doors to a
//! worldspace and the map marker nearest them), and one pass over the
//! navmeshes ([`facts`]).
//!
//! # Exterior windows (`partition`)
//!
//! Every exterior map is one window of the map stage's size
//! ([`partition::Limits::window_side`]). A worldspace the world file does
//! not skip, with references, gets:
//!
//! - one window per map marker, centred
//!   [`partition::CENTRE_PULL`] of the way from the marker to the mean of
//!   the doors, quest references and unique named people within a window of
//!   it, the marker kept [`partition::MARKER_MARGIN_SHARE`] of the side from
//!   every edge;
//! - with no marker, windows over its quest content (each centred on the
//!   most content no earlier window holds), at most
//!   `max_windows_per_worldspace`.
//!
//! Windows never overlap: two that would are moved apart along the axis of
//! the smaller overlap while every marker keeps its margin; when they
//! cannot be, the second's markers join the first's window (one area, every
//! marker's `ShowMap` marks it). A window taken from an override's layer
//! file is never moved. Nothing outside every window is built, and no map
//! is ever made for wilderness: the report counts the references left out
//! (and the doors, quest references and named people among them).
//!
//! # Areas
//!
//! One area per marker window (named after its named marker nearest the
//! window's centre; the other markers are aliases), one per worldspace
//! without a marker (its windows its maps, named by the worldspace).
//!
//! # Interiors
//!
//! Every cell of every cluster is a map (a cell without navmesh is left
//! out: the map stage has no floor for it). A cluster whose door stands in
//! a window belongs to that window's area and is linked by its doors
//! (`Entry::Door`). One whose doors all stand outside every window
//! belongs to the area of its anchor marker and is reached from the town
//! map (`Entry::Remote`). One with no door to a kept worldspace is
//! **isolated**: its maps are built and registered (a script's `MoveTo`
//! resolves) but no area leads there.
//!
//! # Kind
//!
//! The **covered share** of an area's first exterior window: of the
//! sample points (every `sample_spacing` units) that some navmesh triangle
//! covers, the share with two or more walk levels (heights more than
//! `level_gap` apart) over them; and the **interiors at its doors**: the
//! interior cells with a door standing in the window. An area is a **hub**
//! when the share is at least `hub_min_covered_share` and at least
//! `hub_min_interiors` interiors stand at its doors (a dense town stacked on
//! walkways); else **open**. Only an override's `kind` wins over the
//! measure (an override's layer file gives maps and dials, never the kind);
//! an area with no exterior window is **interior**.
//!
//! Entrances (at most 32): every exterior map of the area; a hub adds
//! every interior with a door to the outside (its own town map first), and
//! an open area every remote interior; never an interior whose doors to the
//! outside are all locked (a town-map entrance would pass the lock).
//! An area with no entrance is no city (its maps stay).
//!
//! # World map (`project`)
//!
//! Each worldspace's offset onto the main one from the teleport doors
//! between them (the median displacement), else an interior's doors into
//! both, else its parent's. The main worldspace's world map cells (`MNAM`)
//! map onto the world's pixels at one scale, north up, inside a margin;
//! each area at its first marker (or its window), moved to the nearest
//! free pixel when its circle would meet another's. The base areas are
//! hidden and parked in the corner (`emit::city::write_cities`).
//!
//! # Outputs
//!
//! `world.layer.toml` (the generated layer file, `world = "world-plan.json"`),
//! `world-plan.json` (the partition), `world-areas.json` (the areas, their
//! entrances and numbers: what `test-story`'s area steps resolve),
//! `world-report.md` (the partition table, the measurements, the limits and
//! everything left out). `--plan-only` stops there; else `all` builds the
//! layer and [`finish`] writes the city table and the entrances' hexes.

pub mod config;
pub mod encounters;
pub mod facts;
pub mod hd_worldmap;
pub mod masters;
pub mod overland;
pub mod partition;
pub mod project;
pub mod report;
pub mod slides;
pub mod spacing;
pub mod voice;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{ConvertError, Inputs};

pub use config::WorldConfig;
pub use partition::Partition;

/// The generated layer file, in `--out`.
pub const LAYER_FILE: &str = "world.layer.toml";
/// The partition, beside it.
pub const PLAN_FILE: &str = "world-plan.json";
/// The areas, for `test-story` and readers.
pub const AREAS_FILE: &str = "world-areas.json";
/// The report.
pub const REPORT_FILE: &str = "world-report.md";
/// The town picture every world area shares (its code).
pub const PICTURE_CODE: &str = "world";

fn io(path: &Path) -> impl Fn(std::io::Error) -> ConvertError + '_ {
    move |source| ConvertError::Io {
        path: path.to_owned(),
        source,
    }
}

fn fail(m: impl std::fmt::Display) -> ConvertError {
    ConvertError::stage("world", m)
}

/// One entrance of `world-areas.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntranceRow {
    pub index: usize,
    pub map: String,
    /// The built map's entrance; -1 before the build.
    pub elevation: i32,
    pub hex: i32,
    pub label: String,
    /// The map number; -1 before the build.
    pub number: i32,
    /// The map on which the player finds it: the town map shows it only then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_on: Option<String>,
}

/// One area of `world-areas.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreaRow {
    pub area: u32,
    pub name: String,
    pub marker: Option<String>,
    /// Every marker whose `ShowMap` marks this area.
    pub markers: Vec<String>,
    pub editor_id: String,
    pub worldspace: String,
    pub kind: String,
    pub maps: Vec<String>,
    pub entrances: Vec<EntranceRow>,
    pub world_xy: Option<[f32; 2]>,
    pub map_xy: [i32; 2],
    pub start_known: bool,
}

/// `world-areas.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreasFile {
    pub schema_version: u32,
    pub game: String,
    pub layer: String,
    pub start_map: String,
    /// Whether the entrances' hexes are the built maps' (`finish`).
    pub built: bool,
    pub areas: Vec<AreaRow>,
    /// Maps no area leads to (isolated interiors).
    pub isolated_maps: Vec<String>,
}

/// The area numbers a partition's areas get: the first free numbers of
/// the base table, in order (as `emit::city::write_cities` numbers them).
pub fn area_numbers(p: &Partition) -> Vec<u32> {
    (0..=partition::MAX_AREA)
        .filter(|n| !p.limits.base_areas.contains(n))
        .take(p.areas.len())
        .collect()
}

/// `world-areas.json` of a partition; `built` gives each entrance map's
/// (number, elevation, hex) after the build, and `at` a satellite area's
/// (by index) own (elevation, hex) on its entrance map.
pub fn areas_file(
    p: &Partition,
    built: Option<&BTreeMap<String, (u32, i32, i32)>>,
    at: &BTreeMap<usize, (i32, i32)>,
) -> AreasFile {
    let numbers = area_numbers(p);
    let label_of: BTreeMap<&str, &str> = p
        .maps
        .iter()
        .map(|m| (m.stem.as_str(), m.label.as_str()))
        .collect();
    AreasFile {
        schema_version: 1,
        game: p.game.clone(),
        layer: p.name.clone(),
        start_map: p.start.clone(),
        built: built.is_some(),
        areas: p
            .areas
            .iter()
            .zip(&numbers)
            .enumerate()
            .map(|(k, (a, n))| AreaRow {
                area: *n,
                name: a.name.clone(),
                marker: a.markers.first().cloned(),
                markers: a.markers.clone(),
                editor_id: a.editor_id.clone(),
                worldspace: a.worldspace.clone(),
                kind: a.kind.name().to_owned(),
                maps: a.maps.clone(),
                entrances: a
                    .entrances
                    .iter()
                    .enumerate()
                    .map(|(index, stem)| {
                        let (number, mut elevation, mut hex) = built
                            .and_then(|b| b.get(stem))
                            .map_or((-1, -1, -1), |(n, e, h)| (*n as i32, *e, *h));
                        if let Some((e, h)) = at.get(&k).filter(|_| index == 0) {
                            (elevation, hex) = (*e, *h);
                        }
                        EntranceRow {
                            index,
                            map: stem.clone(),
                            elevation,
                            hex,
                            label: label_of
                                .get(stem.as_str())
                                .copied()
                                .unwrap_or("")
                                .to_owned(),
                            number,
                            found_on: None,
                        }
                    })
                    .collect(),
                world_xy: a.world_xy,
                map_xy: a.map_xy,
                start_known: a.start_known,
            })
            .collect(),
        isolated_maps: p
            .maps
            .iter()
            .filter(|m| m.area.is_none())
            .map(|m| m.stem.clone())
            .collect(),
    }
}

fn json<T: Serialize>(value: &T) -> Result<String, ConvertError> {
    serde_json::to_string_pretty(value)
        .map(|t| t + "\n")
        .map_err(fail)
}

/// Reads an override's layer file as raw tables: every map's slice keys
/// (its slice file's, the top-level `[readability]`, `render_target`,
/// `[backdrop]` and `[routes]` under them, `[all_maps]` and the entry over
/// them), plus `hub` and `[hub_options]` for rendered whole-world hubs.
pub fn override_layer(path: &Path, shown: &str) -> Result<partition::OverrideLayer, ConvertError> {
    let text = std::fs::read_to_string(path).map_err(io(path))?;
    let file: toml::Table = toml::from_str(&text).map_err(|e| fail(format!("{shown}: {e}")))?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let hub_options = file
        .get("hub_options")
        .and_then(toml::Value::as_table)
        .cloned();
    let render_target = file.get("render_target").cloned();
    let backdrop = file
        .get("backdrop")
        .and_then(toml::Value::as_table)
        .cloned();
    let routes = file.get("routes").and_then(toml::Value::as_table).cloned();
    let mut out = partition::OverrideLayer {
        file: shown.to_owned(),
        hub: file
            .get("hub")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
        hub_options,
        render_target: render_target.clone(),
        backdrop: backdrop.clone(),
        routes: routes.clone(),
        ..partition::OverrideLayer::default()
    };
    for key in [
        "start",
        "presence_copies",
        "with_interiors",
        "close_unreached",
    ] {
        if file.contains_key(key) {
            out.not_applied.push(key.to_owned());
        }
    }
    let readability = file.get("readability").cloned();
    let all_maps = file
        .get("all_maps")
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    if let Some(team) = file
        .get("sim_options")
        .and_then(|t| t.get("team_factions"))
        .and_then(toml::Value::as_array)
    {
        out.team_factions = team
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
    }
    let Some(maps) = file.get("maps").and_then(toml::Value::as_array) else {
        return Ok(out);
    };
    let mut first_exterior: Option<toml::Table> = None;
    for (n, entry) in maps.iter().enumerate() {
        let Some(entry) = entry.as_table() else {
            continue;
        };
        let mut over = entry.clone();
        let mut table = match over
            .remove("slice")
            .and_then(|v| v.as_str().map(str::to_owned))
        {
            Some(name) => match crate::config::SliceSpec::preset(&name) {
                Some(preset) => crate::layer::slice_table(&preset),
                None => {
                    let p = dir.join(&name);
                    let text = std::fs::read_to_string(&p).map_err(io(&p))?;
                    toml::from_str::<toml::Table>(&text)
                        .map_err(|e| fail(format!("{shown} maps[{n}]: {name}: {e}")))?
                }
            },
            None => toml::Table::new(),
        };
        if let Some(r) = &readability {
            table.entry("readability").or_insert_with(|| r.clone());
        }
        if let Some(rt) = &render_target {
            table.entry("render_target").or_insert_with(|| rt.clone());
        }
        if let Some(bd) = &backdrop {
            table
                .entry("backdrop")
                .or_insert_with(|| toml::Value::Table(bd.clone()));
        }
        if let Some(rt) = &routes {
            table
                .entry("routes")
                .or_insert_with(|| toml::Value::Table(rt.clone()));
        }
        for (k, v) in &all_maps {
            table.insert(k.clone(), v.clone());
        }
        for (k, v) in &over {
            table.insert(k.clone(), v.clone());
        }
        let stem = table
            .get("map")
            .and_then(toml::Value::as_str)
            .map(str::to_owned);
        if let Some(id) = table
            .get("interior")
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
        {
            let stem = stem.ok_or_else(|| {
                fail(format!(
                    "{shown} maps[{n}]: an interior needs map = \"<stem>\""
                ))
            })?;
            // The first exterior's keys under an interior's own.
            let mut full = first_exterior.clone().unwrap_or_default();
            for key in [
                "map_center",
                "levels",
                "navmesh_only",
                "vertex_color_floor",
                "entrance",
                "map",
                "name",
                "districts",
                "split",
            ] {
                full.remove(key);
            }
            for (k, v) in table {
                full.insert(k, v);
            }
            out.interiors.push((stem, id, full));
        } else {
            let stem = stem
                .or_else(|| full_name(&table))
                .ok_or_else(|| fail(format!("{shown} maps[{n}]: no map stem")))?;
            let world = table
                .get("worldspace")
                .and_then(toml::Value::as_str)
                .unwrap_or("")
                .to_owned();
            let centre = table
                .get("map_center")
                .and_then(toml::Value::as_array)
                .and_then(|a| Some([a.first()?.as_float()? as f32, a.get(1)?.as_float()? as f32]))
                .or_else(|| {
                    let x = table.get("x")?.as_array()?;
                    let y = table.get("y")?.as_array()?;
                    let mid = |a: &Vec<toml::Value>| -> Option<f32> {
                        let lo = a.first()?.as_integer()? as f32;
                        let hi = a.get(1)?.as_integer()? as f32;
                        Some((lo + hi + 1.0) * 0.5 * facts::CELL_UNITS)
                    };
                    Some([mid(x)?, mid(y)?])
                })
                .ok_or_else(|| fail(format!("{shown} maps[{n}]: no map_center or cell range")))?;
            if first_exterior.is_none() {
                first_exterior = Some(table.clone());
            }
            out.exteriors.push((stem, world, centre, table));
        }
    }
    Ok(out)
}

fn full_name(table: &toml::Table) -> Option<String> {
    table.get("name").and_then(toml::Value::as_str).map(|n| {
        n.chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase()
    })
}

/// The world's base tables from the Fallout 2 install: the first map
/// number a layer may use, the area numbers the base `city.txt` uses, the
/// world's size.
pub fn base_limits(
    f2: &Path,
    window_side: f32,
) -> Result<(partition::Limits, [i32; 2]), ConvertError> {
    use vault_formats::fallout2::city::CityTable;
    use vault_formats::fallout2::maps::MapsTable;
    use vault_formats::fallout2::text::{Diagnostics, SectionedText};
    let master = crate::config::f2_master(f2)?;
    let maps_txt = crate::config::f2_file_in(f2, master.as_deref(), "data/maps.txt")?;
    let city = crate::config::f2_file_in(f2, master.as_deref(), "data/city.txt")?;
    let worldmap = crate::config::f2_file_in(f2, master.as_deref(), "data/worldmap.txt")?;
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(&maps_txt, &mut notes).map_err(fail)?;
    let highest = maps.records().map(|r| r.number + 1).max().unwrap_or(0);
    let first_map = highest.max(maps.count() as u32).max(66);
    let world = emit::city::world_size(&worldmap, &maps_txt).map_err(fail)?;
    let sections =
        SectionedText::parse("data/city.txt", &city, &mut Diagnostics::default()).map_err(fail)?;
    let base_areas: BTreeSet<u32> = sections
        .numbered("area")
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    // Parsed once to check the base file reads.
    CityTable::parse(&city, &maps, world, &mut notes).map_err(fail)?;
    Ok((
        partition::Limits {
            first_map,
            base_areas,
            window_side,
        },
        world,
    ))
}

/// The map window's side for the default readability dials.
pub fn default_window_side() -> Result<f32, ConvertError> {
    let projection =
        foundry_render::Projection::new(&foundry_render::Calibration::default()).map_err(fail)?;
    Ok(mir::MapWindow::from_center([0.0, 0.0], projection.tile_units()).size)
}

/// What [`plan`] produced.
pub struct Planned {
    pub partition: Partition,
    pub projection: project::Projection,
    pub layer_file: PathBuf,
    pub timings: Vec<(String, std::time::Duration)>,
    pub facts_summary: report::FactsSummary,
}

/// Everything a run needs.
pub struct WorldRun<'a> {
    pub install: &'a crate::source::Install,
    pub f2: &'a Path,
    pub out: &'a Path,
    /// The world file.
    pub config: &'a Path,
    pub filter: &'a [String],
    pub jobs: usize,
    /// Maps the map stage could not build in an earlier attempt (stem to
    /// the stage's error): built on one elevation (`flatten`), and when that
    /// failed too, left out of the plan (`exclude`, [`drop_failed`]).
    pub retries: &'a Retries,
}

/// What earlier attempts of a world build found ([`EXCLUDED_FILE`]).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Retries {
    /// Maps built on one elevation (`storeys = "one"` with
    /// `clamp_levels`, or `levels = "one"`), with the error of their first
    /// build.
    #[serde(default)]
    pub flattened: BTreeMap<String, String>,
    /// Maps left out, with the error of their flattened build.
    #[serde(default)]
    pub left_out: BTreeMap<String, String>,
}

impl Retries {
    /// Takes a failure of map `stem`: flattened first, then left out.
    pub fn take(&mut self, stem: String, error: String) -> &'static str {
        match self.flattened.entry(stem.clone()) {
            std::collections::btree_map::Entry::Occupied(_) => {
                self.left_out.insert(stem, error);
                "leaving it out"
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(error);
                "building it on one elevation"
            }
        }
    }
}

/// `<out>/world-excluded.json`: the maps the map stage could not build,
/// with its error, found by [`failing_map`] and left out of the next plan.
pub const EXCLUDED_FILE: &str = "world-excluded.json";

/// The map a map stage error names (`maps/<stem>.map`, `map <stem>: ...`
/// or `map <stem>, ...`), when it is a map of the partition.
pub fn failing_map(error: &str, p: &Partition) -> Option<String> {
    let stems: BTreeSet<&str> = p.maps.iter().map(|m| m.stem.as_str()).collect();
    // The builder's one-way link check: the first link written but not
    // planned (or planned but not written) names the map, its source, or
    // its destination when the source is a stub map.
    if let Some(rest) = error.split_once("one-way links written {").map(|(_, r)| r)
        && let Some((written, planned)) = rest.split_once("}, planned {")
    {
        let set = |t: &str| -> BTreeSet<String> {
            t.trim_end_matches('}')
                .split("\", \"")
                .map(|e| e.trim_matches('"').to_owned())
                .filter(|e| !e.is_empty())
                .collect()
        };
        let (w, pl) = (set(written), set(planned));
        let odd = w.symmetric_difference(&pl).next().cloned();
        if let Some(link) = odd {
            let ends: Vec<&str> = link
                .split(" -> ")
                .map(|e| e.split(".map").next().unwrap_or(""))
                .collect();
            for end in ends {
                if stems.contains(end) {
                    return Some(end.to_owned());
                }
            }
        }
    }
    // `maps/<stem>.map` (the written layer's checks).
    let mut rest = error;
    while let Some(at) = rest.find("maps/") {
        let tail = &rest[at + 5..];
        if let Some(end) = tail.find(".map") {
            let stem = &tail[..end];
            if stems.contains(stem) {
                return Some(stem.to_owned());
            }
        }
        rest = tail;
    }
    let mut rest = error;
    while let Some(at) = rest.find("map ") {
        let tail = &rest[at + 4..];
        let stem: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let next = tail[stem.len()..].chars().next();
        if matches!(next, Some(',' | ':')) && stems.contains(stem.as_str()) {
            return Some(stem);
        }
        rest = tail;
    }
    None
}

/// Every map a map stage error names: the map stage lists every map a
/// check refuses in one error, one `; `-separated part each (`map <stem>:
/// ...`, `maps/<stem>.map: ...`, as `finish`'s view border check, the
/// builder's entrance check, the clearance check and the link check write
/// them), so that one build finds them all; each part gives its first map
/// of the partition. Else [`failing_map`]'s one.
pub fn failing_maps(error: &str, p: &Partition) -> Vec<String> {
    let stems: BTreeSet<&str> = p.maps.iter().map(|m| m.stem.as_str()).collect();
    let mut out: Vec<String> = Vec::new();
    if !error.contains("one-way links written {") {
        for part in error.split("; ") {
            if let Some(stem) = first_map_named(part, &stems)
                && !out.contains(&stem)
            {
                out.push(stem);
            }
        }
    }
    if out.is_empty() {
        out.extend(failing_map(error, p));
    }
    out
}

/// The first map of `stems` a part of an error names, as `map <stem>:`,
/// `map <stem>,` or `maps/<stem>.map`, whichever comes first.
fn first_map_named(part: &str, stems: &BTreeSet<&str>) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    let mut consider = |at: usize, stem: &str| {
        if stems.contains(stem) && best.as_ref().is_none_or(|(b, _)| at < *b) {
            best = Some((at, stem.to_owned()));
        }
    };
    for (at, _) in part.match_indices("maps/") {
        let tail = &part[at + 5..];
        if let Some(end) = tail.find(".map") {
            consider(at, &tail[..end]);
        }
    }
    for (at, _) in part.match_indices("map ") {
        let tail = &part[at + 4..];
        let stem: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if matches!(tail[stem.len()..].chars().next(), Some(',' | ':')) {
            consider(at, &stem);
        }
    }
    best.map(|(_, stem)| stem)
}

/// Reads `<out>/world-excluded.json` (empty when absent).
pub fn read_excluded(out: &Path) -> Retries {
    std::fs::read_to_string(out.join(EXCLUDED_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Writes `<out>/world-excluded.json`.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write_excluded(out: &Path, excluded: &Retries) -> Result<(), ConvertError> {
    let path = out.join(EXCLUDED_FILE);
    std::fs::write(&path, json(excluded)?).map_err(io(&path))
}

/// The partition less the maps the map stage could not build (`exclude`:
/// stem to its error), each listed in the report's left-out interiors or
/// maps with the error; an area left with no entrance is dropped.
pub fn drop_failed(p: &mut Partition, exclude: &BTreeMap<String, String>) {
    if exclude.is_empty() {
        return;
    }
    let keep: BTreeSet<String> = p
        .maps
        .iter()
        .filter(|m| !exclude.contains_key(&m.stem))
        .map(|m| m.stem.clone())
        .collect();
    for m in &p.maps {
        if let Some(error) = exclude.get(&m.stem) {
            let what = m
                .interior_editor_id
                .clone()
                .unwrap_or_else(|| format!("exterior map {}", m.stem));
            p.left_out
                .interiors
                .push((what, format!("the map stage could not build it: {error}")));
        }
    }
    for line in drop_unbuilt(p, &keep) {
        p.notes.push(line);
    }
    if !p.maps.iter().any(|m| m.stem == p.start) {
        if let Some(first) = p.areas.first().and_then(|a| a.entrances.first()) {
            p.notes.push(format!(
                "the start map {} was not built; the world starts on {first}",
                p.start
            ));
            p.start = first.clone();
        }
        let start = p.start.clone();
        p.maps.sort_by_key(|m| m.stem != start);
    }
}

/// Reads the plugin, partitions the world and writes the plan files
/// (module notes, "Outputs"), without building.
///
/// # Errors
///
/// When the install or the world file does not resolve, the plugin does
/// not parse, the world does not fit (a [`partition::PartitionError::Cap`]
/// naming the limit) or a file cannot be written.
pub fn plan(run: &WorldRun<'_>) -> Result<Planned, ConvertError> {
    let mut timings = Vec::new();
    let mut clock = std::time::Instant::now();
    let mut lap = |t: &mut Vec<(String, std::time::Duration)>, what: &str| {
        t.push((what.to_owned(), clock.elapsed()));
        clock = std::time::Instant::now();
    };
    let text = std::fs::read_to_string(run.config).map_err(io(run.config))?;
    let config = WorldConfig::from_toml(&text)
        .map_err(|e| fail(format!("{}: {e}", run.config.display())))?;
    let resolved = crate::source::resolve(run.install, None)?;
    let wanted: mir::GameVariant = config.game.parse().map_err(fail)?;
    if resolved.game != wanted {
        return Err(fail(format!(
            "{} is for {}, the install is {}",
            run.config.display(),
            config.game,
            resolved.game.display_name()
        )));
    }
    // The load order: the base master alone, or with every installed DLC
    // (`masters`, `MF_MASTERS`; `masters::load_order`). Every map of the
    // layer extracts the same list.
    let env = std::env::var(config::MASTERS_ENV).ok();
    let order = masters::load_order(&config, &resolved.data_dir, env.as_deref()).map_err(fail)?;
    let mut config = config;
    config.plugins = order.plugins.clone();
    let skip_names: Vec<String> = config.skip_worldspaces.clone();
    let skip = |id: &str| skip_names.iter().any(|g| config::glob(g, id));
    let mut load_notes: Vec<String> = Vec::new();
    let (facts, base_facts) = if config.plugins.len() == 1 {
        let master = &config.plugins[0];
        let path = crate::audit_story::find_file(&resolved.data_dir, master)
            .ok_or_else(|| fail(format!("no {master} in the data directory")))?;
        let bytes = std::fs::read(&path).map_err(io(&path))?;
        lap(&mut timings, "read the master file");
        let loaded = crate::audit_story::load::load(&bytes, master, run.jobs).map_err(fail)?;
        lap(&mut timings, "read and decode the plugin");
        let facts = facts::from_loaded(&loaded, &bytes, &config.game, &skip).map_err(fail)?;
        drop(loaded);
        lap(&mut timings, "door graph and navmeshes");
        (facts, None)
    } else {
        let merged = masters::world_facts(
            &resolved.data_dir,
            &config.plugins,
            &config.game,
            run.jobs,
            &skip,
        )
        .map_err(fail)?;
        lap(
            &mut timings,
            "read and merge the masters, door graph and navmeshes",
        );
        load_notes.extend(masters::count_lines(&merged.counts));
        (merged.facts, Some(merged.base))
    };
    if order.masters == config::Masters::All {
        load_notes.insert(
            0,
            format!(
                "masters = all ({}): {}",
                order.decided_by,
                config.plugins.join(", ")
            ),
        );
        load_notes.extend(order.notes.iter().cloned());
    }
    let summary = report::FactsSummary::of(&facts);
    // A probe: `MF_WORLD_MARKERS=<file>` writes every marker read (no
    // output of the build changes).
    if let Some(path) = std::env::var_os("MF_WORLD_MARKERS") {
        let rows: Vec<String> = facts
            .markers
            .iter()
            .map(|m| {
                let w = facts
                    .worlds
                    .get(&m.world)
                    .map_or("?", |w| w.editor_id.as_str());
                format!(
                    "{}\t{}\t{}\t{}\t{:.0}\t{:.0}",
                    m.form,
                    m.editor_id.as_deref().unwrap_or("-"),
                    m.name.as_deref().unwrap_or("-"),
                    w,
                    m.at[0],
                    m.at[1]
                )
            })
            .collect();
        let _ = std::fs::write(path, rows.join("\n") + "\n");
    }
    let side = default_window_side()?;
    let (limits, world_px) = base_limits(run.f2, side)?;
    let base_dir = run.config.parent().unwrap_or(Path::new("."));
    let mut layers = BTreeMap::new();
    for (o, over) in config.overrides.iter().enumerate() {
        if let Some(file) = &over.layer {
            layers.insert(o, override_layer(&base_dir.join(file), file)?);
        }
    }
    let request = partition::Request {
        facts: &facts,
        config: &config,
        limits: &limits,
        override_layers: &layers,
        filter: run.filter,
        base_windows: None,
    };
    // More masters than the base: the base master's own plan first. Its
    // windows stand in the merged plan as they are, and its maps keep their
    // stems (`masters`, "Base windows", "Stable stems").
    let base = match &base_facts {
        Some(base_facts) => {
            let mut base_config = config.clone();
            base_config.plugins.truncate(1);
            let base_request = partition::Request {
                facts: base_facts,
                config: &base_config,
                ..request
            };
            match partition::partition(&base_request) {
                Ok(base) => Some(base),
                Err(e) => {
                    load_notes.push(format!(
                        "base windows: the base master's own plan failed ({e}); windows and stems are the merged plan's"
                    ));
                    None
                }
            }
        }
        None => None,
    };
    let request = partition::Request {
        base_windows: base.as_ref().map(|b| b.windows.as_slice()),
        ..request
    };
    let mut p = partition::partition(&request).map_err(fail)?;
    if let Some(base) = &base {
        let (matched, renamed) = masters::stable_stems(&mut p, base);
        load_notes.push(format!(
            "stable stems: {matched} of the base-only plan's {} maps matched and keep their stems; {renamed} maps renamed",
            base.maps.len()
        ));
    }
    p.notes.extend(load_notes);
    drop_failed(&mut p, &run.retries.left_out);
    for m in &mut p.maps {
        m.flat = run.retries.flattened.contains_key(&m.stem);
    }
    let mut projection = project::project(&mut p, &facts, world_px);
    spacing::space(&mut p, &mut projection, world_px, config.city_spacing);
    lap(&mut timings, "partition and world map");
    std::fs::create_dir_all(run.out).map_err(io(run.out))?;
    let layer_text = layer_text(&p, &config, &layers)?;
    let layer_file = run.out.join(LAYER_FILE);
    std::fs::write(&layer_file, &layer_text).map_err(io(&layer_file))?;
    let plan_path = run.out.join(PLAN_FILE);
    std::fs::write(&plan_path, json(&p)?).map_err(io(&plan_path))?;
    let areas_path = run.out.join(AREAS_FILE);
    std::fs::write(&areas_path, json(&areas_file(&p, None, &BTreeMap::new()))?)
        .map_err(io(&areas_path))?;
    let report_path = run.out.join(REPORT_FILE);
    let text = report::markdown(&p, &projection, &summary, &layers, world_px, None);
    std::fs::write(&report_path, text).map_err(io(&report_path))?;
    lap(&mut timings, "write the plan");
    Ok(Planned {
        partition: p,
        projection,
        layer_file,
        timings,
        facts_summary: summary,
    })
}

/// The generated layer file of a partition.
pub fn layer_text(
    p: &Partition,
    config: &WorldConfig,
    layers: &BTreeMap<usize, partition::OverrideLayer>,
) -> Result<String, ConvertError> {
    let mut top = toml::Table::new();
    top.insert("name".into(), toml::Value::String(p.name.clone()));
    top.insert("start".into(), toml::Value::String(p.start.clone()));
    top.insert("world".into(), toml::Value::String(PLAN_FILE.into()));
    // Every map is reached through the world map, not from the start
    // map's links: closing what the start does not reach would close
    // nearly the whole world.
    top.insert("close_unreached".into(), toml::Value::Boolean(false));
    for (k, v) in &config.layer {
        top.insert(k.clone(), v.clone());
    }
    if !config.all_maps.is_empty() {
        top.insert(
            "all_maps".into(),
            toml::Value::Table(config.all_maps.clone()),
        );
    }
    let game = toml::Value::String(config.game.clone());
    let plugins = toml::Value::Array(
        config
            .plugins
            .iter()
            .map(|s| toml::Value::String(s.clone()))
            .collect(),
    );
    let int_pair = |a: i32, b: i32| {
        toml::Value::Array(vec![
            toml::Value::Integer(a.into()),
            toml::Value::Integer(b.into()),
        ])
    };
    let mut maps: Vec<toml::Value> = Vec::new();
    for m in &p.maps {
        let mut t = toml::Table::new();
        t.insert("name".into(), toml::Value::String(m.stem.clone()));
        t.insert("game".into(), game.clone());
        t.insert("plugins".into(), plugins.clone());
        t.insert("map".into(), toml::Value::String(m.stem.clone()));
        t.insert("interior_depth".into(), toml::Value::Integer(0));
        match (&m.worldspace, m.cells, m.centre) {
            (Some(world), Some(cells), Some(centre)) => {
                t.insert("worldspace".into(), toml::Value::String(world.clone()));
                t.insert("x".into(), int_pair(cells[0], cells[1]));
                t.insert("y".into(), int_pair(cells[2], cells[3]));
                // Stacked walks (a deck over the shore, walkways over a
                // crater) become levels, each its own elevation, so that a
                // door on any of them finds its ground.
                t.insert("levels".into(), toml::Value::String("auto".into()));
                // A way off the map: a town-map exit beside its entrance
                // (the town map's Town/World button leads on to the world
                // map; `test-story`'s `travel_area` takes it).
                t.insert("world_exit".into(), toml::Value::Boolean(true));
                // The entrance is sought by the window's centre, never at
                // a door on its edge (outside the engine's view border, the
                // map would not load).
                t.insert(
                    "entrance".into(),
                    toml::Value::Array(vec![
                        toml::Value::Float(f64::from(centre[0].round())),
                        toml::Value::Float(f64::from(centre[1].round())),
                    ]),
                );
                t.insert(
                    "map_center".into(),
                    toml::Value::Array(vec![
                        toml::Value::Float(f64::from(centre[0].round())),
                        toml::Value::Float(f64::from(centre[1].round())),
                    ]),
                );
                if let Some(side) = m.window_side {
                    // An exterior map's window side is `200 * units_per_hex`
                    // source units (`MAP_SIDE_SQUARES * 2 * units_per_hex`).
                    let mut readability = toml::Table::new();
                    readability.insert(
                        "units_per_hex".into(),
                        toml::Value::Float((f64::from(side) / 200.0).clamp(20.0, 280.0)),
                    );
                    t.insert("readability".into(), toml::Value::Table(readability));
                }
            }
            _ => {
                let id = m.interior_id.clone().ok_or_else(|| {
                    fail(format!("map {} is neither exterior nor interior", m.stem))
                })?;
                t.insert(
                    "worldspace".into(),
                    toml::Value::String(p.main_worldspace.clone()),
                );
                t.insert("x".into(), int_pair(0, 0));
                t.insert("y".into(), int_pair(0, 0));
                t.insert("interior".into(), toml::Value::String(id));
                // A slice's interior is reached through a door; the world
                // extract names it outright and reads no depth.
                t.insert("interior_depth".into(), toml::Value::Integer(1));
                t.insert("place_disabled".into(), toml::Value::Boolean(true));
                t.insert("storeys".into(), toml::Value::String("auto".into()));
                // Entered from the town map, its doors out leading into
                // land no window holds: without a town-map exit of its own
                // the player could never leave.
                let entered = p.areas.iter().any(|a| a.entrances.contains(&m.stem));
                if m.entry == Some(partition::Entry::Remote) && entered {
                    t.insert("town_exit".into(), toml::Value::Boolean(true));
                }
            }
        }
        // An interior's window placed so that its walkable extent is
        // centred in the engine's view border (`fit_view_border`, as the
        // backdrop profile does): a big cave's entrance by its first door
        // otherwise falls outside the border and the engine refuses the
        // map. (An exterior keeps its window, with its entrance at its
        // centre.)
        if !m.is_exterior() {
            let mut readability = toml::Table::new();
            readability.insert("fit_view_border".into(), toml::Value::Boolean(true));
            t.insert("readability".into(), toml::Value::Table(readability));
        }
        if m.flat {
            // An earlier build of it failed: one elevation.
            if m.is_exterior() {
                t.insert("levels".into(), toml::Value::String("one".into()));
            } else {
                t.insert("storeys".into(), toml::Value::String("one".into()));
                t.insert("clamp_levels".into(), toml::Value::Boolean(true));
                // Its entrance at the middle of its floor, not by its first
                // door (a door at the far end of a big cave lies outside
                // the engine's view border).
                if let Some(c) = m.interior_centre {
                    t.insert(
                        "entrance".into(),
                        toml::Value::Array(vec![
                            toml::Value::Float(f64::from(c[0].round())),
                            toml::Value::Float(f64::from(c[1].round())),
                        ]),
                    );
                }
            }
        }
        if let Some(over) = &m.table {
            for (k, v) in over {
                // An override's dials go over the world's, key by key.
                if k == "readability"
                    && let (Some(toml::Value::Table(mine)), Some(theirs)) =
                        (t.get_mut("readability"), v.as_table())
                {
                    for (rk, rv) in theirs {
                        mine.insert(rk.clone(), rv.clone());
                    }
                    continue;
                }
                // The window, the extract and the stem stay the world's.
                if [
                    "x",
                    "y",
                    "interior_depth",
                    "map",
                    "name",
                    "plugins",
                    "game",
                    "interior",
                    "worldspace",
                ]
                .contains(&k.as_str())
                {
                    continue;
                }
                t.insert(k.clone(), v.clone());
            }
        }
        if m.is_exterior()
            && let Some(area) = m.area.and_then(|a| p.areas.get(a))
            && area.kind == config::Kind::Hub
            && let Some(over) = area.override_of.as_deref().and_then(|pat| {
                config
                    .overrides
                    .iter()
                    .enumerate()
                    .find(|(_, o)| o.area == pat)
                    .and_then(|(idx, _)| layers.get(&idx))
            })
            && over.hub
        {
            t.insert("hub".into(), toml::Value::Boolean(true));
            if let Some(opts) = &over.hub_options {
                t.insert("hub_options".into(), toml::Value::Table(opts.clone()));
            }
        }
        maps.push(toml::Value::Table(t));
    }
    top.insert("maps".into(), toml::Value::Array(maps));
    let mut sim = config.sim_options.clone().unwrap_or_default();
    let mut teams: BTreeSet<String> = sim
        .get("team_factions")
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    for l in layers.values() {
        teams.extend(l.team_factions.iter().cloned());
    }
    if !teams.is_empty() {
        sim.insert(
            "team_factions".into(),
            toml::Value::Array(teams.into_iter().map(toml::Value::String).collect()),
        );
    }
    let body = toml::to_string(&top).map_err(fail)?;
    let mut text = format!(
        "# Generated by `mojave-convert world` from the world file of {} ({} areas, {} maps); \
         do not edit: change the world file and run again.\n",
        p.game,
        p.areas.len(),
        p.maps.len()
    );
    text.push_str(&body);
    if !sim.is_empty() {
        let mut wrap = toml::Table::new();
        wrap.insert("sim_options".into(), toml::Value::Table(sim));
        text.push('\n');
        text.push_str(&toml::to_string(&wrap).map_err(fail)?);
    }
    Ok(text)
}

/// A marker's place on a built map, (elevation, hex), from its entrance
/// map's stem and its form key.
pub type MarkerHex<'a> = dyn Fn(&str, &str) -> Option<(i32, i32)> + 'a;

/// One town-map entrance of a rendered hub area inside a whole-world layer.
#[derive(Debug, Clone)]
pub struct WorldHubEntrance {
    pub map_number: u32,
    pub stem: String,
    pub x: i32,
    pub y: i32,
    pub label: String,
    pub elevation: i32,
    pub hex: i32,
    pub orientation: i32,
}

/// The built town picture and entrances of one rendered hub area inside a
/// whole-world layer.
#[derive(Debug, Clone)]
pub struct WorldHubFinish {
    pub exterior_stem: String,
    pub picture_row: u32,
    pub picture_path: String,
    pub pocket_stems: Vec<String>,
    pub entrances: Vec<WorldHubEntrance>,
    pub lines: Vec<String>,
}

/// What [`finish`] did, for the map report.
#[derive(Debug, Clone, Default)]
pub struct Finished {
    pub lines: Vec<String>,
}

/// Adds the further maps of interiors with more than three storeys
/// (contracts 14.56; the first map's stem and its own) to the plan: behind
/// the first map in its area, with its name. No entrance: a further map is
/// entered by its stairs and doors.
pub fn add_further(p: &mut Partition, further: &[(String, String)]) {
    let mut after: BTreeMap<&str, usize> = BTreeMap::new();
    for (first, stem) in further {
        let n = after.entry(first).or_insert(0);
        *n += 1;
        let Some(at) = p.maps.iter().position(|m| &m.stem == first) else {
            continue;
        };
        let map = partition::PlannedMap {
            stem: stem.clone(),
            ..p.maps[at].clone()
        };
        p.maps.push(map);
        for area in &mut p.areas {
            if let Some(k) = area.maps.iter().position(|s| s == first) {
                area.maps
                    .insert((k + *n).min(area.maps.len()), stem.clone());
            }
        }
    }
}

/// The world layer's city table, lookup names and town picture, after the
/// maps are built and before the layer is written (`crate::layer`), and
/// `<out>/world-areas.json` with the built entrances.
///
/// # Errors
///
/// When a map of the plan was not built, the tables do not take the
/// areas, or the file cannot be written.
pub fn finish(
    inputs: &Inputs,
    plan_text: &str,
    built: &mut map_builder::BuiltLayer,
    marker_hex: &MarkerHex<'_>,
    hubs: &[WorldHubFinish],
    further: &[(String, String)],
) -> Result<Finished, ConvertError> {
    let mut p: Partition =
        serde_json::from_str(plan_text).map_err(|e| fail(format!("{PLAN_FILE}: {e}")))?;
    add_further(&mut p, further);
    let mut lines = Vec::new();
    // Each built map by stem.
    let mut by_stem: BTreeMap<String, (u32, i32, i32)> = BTreeMap::new();
    for m in &built.maps {
        let stem = m
            .file
            .trim_start_matches("maps/")
            .trim_end_matches(".map")
            .to_owned();
        by_stem.insert(
            stem,
            (
                m.number,
                i32::from(m.entrance_elevation),
                m.report.entry_hex,
            ),
        );
    }
    // The engine refuses a map whose entry hex lies outside its view
    // border: every such map is named at once (`failing_maps`), so that
    // `world` builds each again on one elevation, its entrance mid-floor.
    let outside: Vec<String> = built
        .maps
        .iter()
        .filter(|m| !map_builder::inside_view_border(m.report.entry_hex))
        .map(|m| {
            format!(
                "map {}: entry hex {} is outside the engine's view border",
                m.file.trim_start_matches("maps/").trim_end_matches(".map"),
                m.report.entry_hex
            )
        })
        .collect();
    if !outside.is_empty() {
        return Err(fail(outside.join("; ")));
    }
    // Rendered hub areas inside this whole-world layer: update their area
    // entrances and exterior map entries to their built pocket stems before
    // `drop_unbuilt` prunes missing stems.
    let mut hub_by_area: BTreeMap<usize, &WorldHubFinish> = BTreeMap::new();
    for hub in hubs {
        if let Some(a) = p.areas.iter().position(|area| {
            area.entrances.iter().any(|s| s == &hub.exterior_stem)
                || area.maps.iter().any(|s| s == &hub.exterior_stem)
        }) {
            hub_by_area.insert(a, hub);
            let mut new_entrances: Vec<String> = Vec::new();
            for e in &hub.entrances {
                if !new_entrances.contains(&e.stem) {
                    new_entrances.push(e.stem.clone());
                }
            }
            if !new_entrances.is_empty() {
                p.areas[a].entrances = new_entrances;
            }
            if let Some(pos) = p.areas[a].maps.iter().position(|s| s == &hub.exterior_stem) {
                p.areas[a]
                    .maps
                    .splice(pos..=pos, hub.pocket_stems.iter().cloned());
            }
            if let Some(pos) = p.maps.iter().position(|m| m.stem == hub.exterior_stem) {
                let template = p.maps[pos].clone();
                let replacements: Vec<partition::PlannedMap> = hub
                    .pocket_stems
                    .iter()
                    .map(|stem| partition::PlannedMap {
                        stem: stem.clone(),
                        ..template.clone()
                    })
                    .collect();
                p.maps.splice(pos..=pos, replacements);
            }
            lines.extend(hub.lines.iter().cloned());
        }
    }
    let built_stems: BTreeSet<String> = by_stem.keys().cloned().collect();
    lines.extend(drop_unbuilt(&mut p, &built_stems));
    // Re-match hub areas after any dropped areas shifted indices.
    let mut hub_by_area_after: BTreeMap<usize, &WorldHubFinish> = BTreeMap::new();
    for hub in hubs {
        let first_stem = hub
            .entrances
            .first()
            .map(|e| e.stem.as_str())
            .or_else(|| hub.pocket_stems.first().map(String::as_str))
            .unwrap_or(hub.exterior_stem.as_str());
        if let Some(a) = p.areas.iter().position(|area| {
            area.entrances.iter().any(|s| s == first_stem)
                || area.maps.iter().any(|s| s == first_stem)
        }) {
            hub_by_area_after.insert(a, hub);
        }
    }
    let hub_by_area = hub_by_area_after;
    // Ground a window cuts off: an entrance of its own, behind the area's
    // others (contracts 14.138).
    let CutOffEntrances {
        rows: cut_off,
        finds,
        lines: notes,
    } = cut_off_entrances(&p, built, &hub_by_area);
    lines.extend(notes);
    // Lookup names: the area's name for its exterior entrances, the
    // cell's label for an interior's (or the hub's planned labels).
    let maps_path = "data/maps.txt";
    let maps_txt = built
        .layer
        .files()
        .get(maps_path)
        .cloned()
        .ok_or_else(|| fail("the layer has no data/maps.txt"))?;
    let label_of: BTreeMap<&str, &str> = p
        .maps
        .iter()
        .map(|m| (m.stem.as_str(), m.label.as_str()))
        .collect();
    let clean = |s: &str| -> String {
        let t: String = s
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    ' '
                }
            })
            .filter(|c| !matches!(c, ';' | ',' | '=' | '[' | ']'))
            .collect();
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut t: String = t.chars().take(40).collect();
        while t.ends_with(' ') {
            t.pop();
        }
        if t.is_empty() { "Map".to_owned() } else { t }
    };
    let mut wanted: BTreeMap<u32, String> = BTreeMap::new();
    for (a, area) in p.areas.iter().enumerate() {
        if let Some(hub) = hub_by_area.get(&a) {
            for e in &hub.entrances {
                let name = if emit::city::lookup_name_ok(&clean(&e.label)) {
                    clean(&e.label)
                } else {
                    e.stem.clone()
                };
                wanted.insert(e.map_number, name);
            }
            continue;
        }
        let further = cut_off.get(&a).into_iter().flatten().map(|e| &e.map);
        for stem in area.entrances.iter().chain(further) {
            let (number, _, _) = by_stem[stem];
            let label = label_of.get(stem.as_str()).copied().unwrap_or(stem);
            let name = if emit::city::lookup_name_ok(&clean(label)) {
                clean(label)
            } else {
                stem.clone()
            };
            wanted.insert(number, name);
        }
    }
    let names = emit::maps_table::unique_lookup_names(&maps_txt, &wanted).map_err(fail)?;
    let maps_txt = emit::maps_table::set_lookup_names(&maps_txt, &names).map_err(fail)?;
    built
        .layer
        .insert(maps_path, maps_txt.clone())
        .map_err(fail)?;
    // One shared flat town picture for non-hub areas (skipped only when
    // every area in the layer has its own rendered hub picture).
    let needs_shared = (0..p.areas.len()).any(|a| !hub_by_area.contains_key(&a));
    let shared_picture_row = if needs_shared {
        let base_list = inputs.f2_file(emit::townmap::INTERFACE_LIST)?;
        let [w, h] = emit::townmap::VISIBLE_SIZE;
        let fill = 1u8;
        let image = vec![fill; (w * h) as usize];
        let picture = emit::townmap::add_town_picture(
            &mut built.layer,
            &base_list,
            PICTURE_CODE,
            &image,
            fill,
        )
        .map_err(fail)?;
        lines.push(format!(
            "town picture `{}` (flat, shared by non-hub areas), interface row {}",
            picture.path, picture.row
        ));
        Some(picture.row)
    } else {
        None
    };
    // An area is entered where its marker's arrival point is, and a marker's
    // own area (a satellite) without one at the marker
    // (`arrival_points`); else at the map's own entrance.
    let mut at: BTreeMap<usize, (i32, i32)> = BTreeMap::new();
    let mut unplaced_entrances = 0usize;
    for (k, area) in p.areas.iter().enumerate() {
        let marker = area.entrance_marker.as_ref().or(area.markers.first());
        if let (Some(marker), Some(stem)) = (marker, area.entrances.first()) {
            match marker_hex(stem, marker) {
                Some(place) => {
                    at.insert(k, place);
                }
                None if area.entrance_marker.is_some() => unplaced_entrances += 1,
                None => {}
            }
        }
    }
    let satellites = p.areas.iter().filter(|a| a.satellite_of.is_some()).count();
    let placed_satellites = at
        .keys()
        .filter(|k| p.areas[**k].entrance_marker.is_some())
        .count();
    lines.push(format!(
        "marker areas entered on another area's map at their marker: {satellites} \
         ({placed_satellites} at a walkable hex by the marker or its arrival point, \
         {unplaced_entrances} at the map's own entrance)"
    ));
    let moved: Vec<String> = at
        .iter()
        .filter(|(k, _)| p.areas[**k].entrance_marker.is_none())
        .map(|(k, (elevation, hex))| {
            let area = &p.areas[*k];
            format!("{} ({} {elevation}:{hex})", area.name, area.entrances[0])
        })
        .collect();
    lines.push(format!(
        "areas entered at their marker's arrival point, not the middle of their map: {}{}{}",
        moved.len(),
        if moved.is_empty() { "" } else { ": " },
        moved.join(", ")
    ));
    // The cities, each circle as large as its neighbours allow
    // (`project::area_sizes`).
    let city_base = inputs.f2_file(emit::city::CITY_PATH)?;
    let worldmap = inputs.f2_file("data/worldmap.txt")?;
    let world = emit::city::world_size(&worldmap, &maps_txt).map_err(fail)?;
    let points: Vec<[i32; 2]> = p.areas.iter().map(|a| a.map_xy).collect();
    let sizes = project::area_sizes(&points, world);
    let mut cities = Vec::new();
    for (a, area) in p.areas.iter().enumerate() {
        let (picture_row, entrances) = if let Some(hub) = hub_by_area.get(&a) {
            let entrances = hub
                .entrances
                .iter()
                .map(|e| {
                    // The hub's map is entered at the arrival point too.
                    let arrival = at
                        .get(&a)
                        .copied()
                        .filter(|_| area.entrances.first() == Some(&e.stem));
                    let (elevation, hex) = arrival.unwrap_or((e.elevation, e.hex));
                    emit::city::HubEntrance {
                        known: true,
                        x: e.x,
                        y: e.y,
                        lookup_name: names
                            .get(&e.map_number)
                            .cloned()
                            .unwrap_or_else(|| e.label.clone()),
                        elevation,
                        hex,
                        orientation: arrival.map_or(e.orientation, |_| -1),
                    }
                })
                .collect();
            (Some(hub.picture_row), entrances)
        } else {
            let further = cut_off.get(&a).into_iter().flatten();
            let entrances: Vec<emit::city::HubEntrance> = area
                .entrances
                .iter()
                .map(|stem| (stem, None))
                .chain(further.map(|e| (&e.map, Some((e.elevation, e.hex)))))
                .enumerate()
                .map(|(k, (stem, own))| {
                    let (number, _, _) = by_stem[stem];
                    // Markers in rows of four on the shared picture.
                    let col = (k % 4) as i32;
                    let row = (k / 4) as i32;
                    let (elevation, hex) = own
                        .or_else(|| at.get(&a).copied().filter(|_| k == 0))
                        .unwrap_or((-1, -1));
                    emit::city::HubEntrance {
                        // One a window cuts off shows once its map was seen.
                        known: own.is_none(),
                        x: 40 + col * 100,
                        y: 30 + row * 50,
                        lookup_name: names.get(&number).cloned().unwrap_or_else(|| stem.clone()),
                        elevation,
                        hex,
                        orientation: -1,
                    }
                })
                .collect();
            (shared_picture_row, entrances)
        };
        cities.push(emit::city::WorldCity {
            city: emit::city::HubCity {
                name: clean(&area.name),
                world_pos: Some(area.map_xy),
                size: sizes[a],
                picture_row,
                entrances,
            },
            known: area.start_known,
            shared: area.satellite_of.is_some(),
        });
    }
    let written = emit::city::write_cities(
        &city_base,
        &maps_txt,
        &cities,
        &emit::city::CitiesOptions {
            world,
            park_base_areas: true,
        },
    )
    .map_err(fail)?;
    built
        .layer
        .insert(emit::city::CITY_PATH, written.bytes.clone())
        .map_err(fail)?;
    let expected = area_numbers(&p);
    if written.areas != expected {
        return Err(fail(format!(
            "city.txt numbered the areas {:?}, the plan {:?}",
            written.areas.first(),
            expected.first()
        )));
    }
    lines.push(format!(
        "city: {} areas `[Area {}]` to `[Area {}]` in a {} by {} world; {} base areas hidden, {} parked in the corner",
        cities.len(),
        written.areas.first().copied().unwrap_or(0),
        written.areas.last().copied().unwrap_or(0),
        world[0],
        world[1],
        written.hidden.len(),
        written.parked.len()
    ));
    let entrances: usize = cities.iter().map(|c| c.city.entrances.len()).sum();
    lines.push(format!("entrances: {entrances}"));
    let count =
        |s: vault_formats::fallout2::city::AreaSize| sizes.iter().filter(|z| **z == s).count();
    lines.push(format!(
        "area circles: {} Large, {} Medium, {} Small (each as large as its neighbours allow)",
        count(vault_formats::fallout2::city::AreaSize::Large),
        count(vault_formats::fallout2::city::AreaSize::Medium),
        count(vault_formats::fallout2::city::AreaSize::Small)
    ));
    // No base random encounter: a journey between two areas of the world
    // must not drop the party on a Fallout 2 encounter map.
    let quiet = emit::worldmap::without_encounters(&worldmap, &maps_txt).map_err(fail)?;
    built
        .layer
        .insert(emit::worldmap::WORLDMAP_PATH, quiet.bytes)
        .map_err(fail)?;
    lines.push(format!(
        "world map table: every random encounter off ({} frequency names set to 0%)",
        quiet.names.len()
    ));
    // Discovery: arriving on an exterior map makes the areas around it
    // known (`discovery`).
    let marks = discovery(&p, &by_stem, &written.areas);
    if !marks.is_empty() {
        let program = emit::int::assemble(
            &discovery_source(&marks, &finds),
            &emit::int::Words::FALLOUT2.with_mods(true),
        )
        .map_err(|e| fail(format!("{DISCOVERY_SCRIPT}: {e}")))?;
        built
            .layer
            .insert(&format!("scripts/{DISCOVERY_SCRIPT}"), program)
            .map_err(fail)?;
        built
            .layer
            .add_global_script(DISCOVERY_SCRIPT, DISCOVERY_REPEAT, 0)
            .map_err(fail)?;
        let pairs: usize = marks.values().map(Vec::len).sum();
        lines.push(format!(
            "discovery: `{DISCOVERY_SCRIPT}` (a global script: map_enter_p_proc, and start every \
             {DISCOVERY_REPEAT} steps): arriving on \
             one of {} exterior maps marks its own areas and those within {:.0} units known \
             ({pairs} map-area pairs)",
            marks.len(),
            p.discovery_radius
        ));
    }
    let mut file = areas_file(&p, Some(&by_stem), &at);
    for (a, further) in cut_off {
        file.areas[a].entrances.extend(further);
    }
    let path = inputs.out.join(AREAS_FILE);
    std::fs::write(&path, json(&file)?).map_err(io(&path))?;
    Ok(Finished { lines })
}

/// What [`cut_off_entrances`] finds.
struct CutOffEntrances {
    /// The further entrances, by area.
    rows: BTreeMap<usize, Vec<EntranceRow>>,
    /// Per exterior map (its number) the maps whose entrances somebody finds
    /// who comes to it.
    finds: BTreeMap<u32, BTreeSet<u32>>,
    /// For the report.
    lines: Vec<String>,
}

/// The entrances of ground a map's window cuts off
/// ([`map_builder::cut_off`]), by area, each behind the area's others, and a
/// line for every such ground; and per exterior map the maps behind the doors
/// of its ground, whose entrances show once somebody was there. An area with a town picture of its own gets
/// none: its picture has no place for it.
fn cut_off_entrances(
    p: &Partition,
    built: &map_builder::BuiltLayer,
    hubs: &BTreeMap<usize, &WorldHubFinish>,
) -> CutOffEntrances {
    let mut out: BTreeMap<usize, Vec<EntranceRow>> = BTreeMap::new();
    let mut finds: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut lines = Vec::new();
    for m in &built.maps {
        let stem = m.file.trim_start_matches("maps/").trim_end_matches(".map");
        let map = p.maps.iter().find(|q| q.stem == stem);
        for cut in &m.cut_off {
            let area = map.and_then(|q| q.area).filter(|a| *a < p.areas.len());
            // The entrance lies behind the ground's door.
            let (number, elevation, hex) = cut.inside;
            let behind = built.maps.iter().find(|m| m.number == number);
            let behind = behind.map_or("", |m| {
                m.file.trim_start_matches("maps/").trim_end_matches(".map")
            });
            let taken = |a: usize| p.areas[a].entrances.len() + out.get(&a).map_or(0, Vec::len);
            let result = match (&cut.refused, area) {
                (Some(why), _) => Err(why.clone()),
                (None, None) => Err("its map is in no area".to_owned()),
                (None, Some(a)) if hubs.contains_key(&a) => {
                    Err("its area has a town picture of its own".to_owned())
                }
                (None, Some(a)) if taken(a) >= partition::MAX_ENTRANCES => Err(format!(
                    "its area has {} entrances already",
                    partition::MAX_ENTRANCES
                )),
                (None, Some(a)) => Ok((a, taken(a))),
            };
            let what = match result {
                Err(why) => format!("no entrance: {why}"),
                Ok((a, index)) => {
                    finds.entry(m.number).or_default().insert(number);
                    out.entry(a).or_default().push(EntranceRow {
                        index,
                        map: behind.to_owned(),
                        elevation: i32::from(elevation),
                        hex,
                        label: p
                            .maps
                            .iter()
                            .find(|q| q.stem == behind)
                            .map(|q| q.label.clone())
                            .unwrap_or_default(),
                        number: number as i32,
                        found_on: Some(stem.to_owned()),
                    });
                    format!(
                        "entrance {index} of area {} behind the door, `{behind}` hex {hex}",
                        p.areas[a].name
                    )
                }
            };
            lines.push(format!(
                "ground the window of `{stem}` cuts off: {} hexes by door {} on elevation {}: {what}",
                cut.size, cut.door, cut.elevation
            ));
        }
    }
    let count: usize = out.values().map(Vec::len).sum();
    lines.insert(
        0,
        format!(
            "entrances for ground a window cuts off: {count} ({} such grounds)",
            lines.len()
        ),
    );
    CutOffEntrances {
        rows: out,
        finds,
        lines,
    }
}

/// The discovery program of a world layer (`[[global_scripts]]`).
pub const DISCOVERY_SCRIPT: &str = "mfworld.int";

/// Discovery (contracts 14.4, "Discovery"): for every built exterior map,
/// by map number, the area numbers arriving there makes known: every area
/// that has the map among its entrances, and every marker-backed area
/// (`!other.markers.is_empty()`) in the same overland campaign whose world
/// position lies within `discovery_radius` of the position of an area the
/// map belongs to (`areas`: the written city table's numbers, in the
/// partition's area order). A child-worldspace area with no source map
/// marker becomes known only when arriving on one of its own exterior maps,
/// never by proximity across worldspaces; and two different worldspaces
/// whose defining plugins differ (for example, the Mojave Wasteland and a
/// separate DLC expedition worldspace whose stitched coordinates overlap)
/// never discover each other by proximity. Sorted, deterministic.
pub fn discovery(
    p: &Partition,
    by_stem: &BTreeMap<String, (u32, i32, i32)>,
    areas: &[u32],
) -> BTreeMap<u32, Vec<u32>> {
    let mut ws_plugin: BTreeMap<&str, &str> = BTreeMap::new();
    let mut all_plugins: BTreeSet<&str> = BTreeSet::new();
    for area in &p.areas {
        if let Some((plug, _)) = area.markers.first().and_then(|m| m.split_once(':')) {
            all_plugins.insert(plug);
            ws_plugin.entry(area.worldspace.as_str()).or_insert(plug);
        }
    }
    for map in &p.maps {
        if let (Some(idx), Some((plug, _))) = (
            map.area,
            map.interior_form.as_deref().and_then(|f| f.split_once(':')),
        ) {
            all_plugins.insert(plug);
            ws_plugin
                .entry(p.areas[idx].worldspace.as_str())
                .or_insert(plug);
        }
    }
    let same_campaign_world = |ws_a: &str, ws_b: &str| -> bool {
        ws_a == ws_b
            || all_plugins.len() <= 1
            || matches!(
                (ws_plugin.get(ws_a), ws_plugin.get(ws_b)),
                (Some(pa), Some(pb)) if pa == pb
            )
    };
    let mut out: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for m in p.maps.iter().filter(|m| m.is_exterior()) {
        let Some(&(number, _, _)) = by_stem.get(&m.stem) else {
            continue;
        };
        let own: Vec<usize> = (0..p.areas.len())
            .filter(|&a| p.areas[a].entrances.contains(&m.stem) || m.area == Some(a))
            .collect();
        let mut known: BTreeSet<u32> = own.iter().filter_map(|a| areas.get(*a).copied()).collect();
        for &a in &own {
            let Some(at) = p.areas[a].world_xy else {
                continue;
            };
            let ws_a = p.areas[a].worldspace.as_str();
            for (b, other) in p.areas.iter().enumerate() {
                if !other.markers.is_empty()
                    && same_campaign_world(ws_a, other.worldspace.as_str())
                    && let Some(bt) = other.world_xy
                    && (bt[0] - at[0]).hypot(bt[1] - at[1]) <= p.discovery_radius
                    && let Some(n) = areas.get(b)
                {
                    known.insert(*n);
                }
            }
        }
        if !known.is_empty() {
            out.insert(number, known.into_iter().collect());
        }
    }
    out
}

/// The discovery program's source (`emit::int`): its `start` (run every
/// [`DISCOVERY_REPEAT`] steps on a map) and its `map_enter_p_proc` both
/// compare `cur_map_index` with each map of `marks` and call
/// `mark_area_known(0, area, 1)` for each of its areas (the first map of a
/// new game is loaded before the global scripts, so arriving there is seen
/// by the repeat).
///
/// `finds`: the maps whose entrances somebody finds who comes to an exterior
/// map (contracts 14.138), shown by `metarule3` 104.
pub fn discovery_source(
    marks: &BTreeMap<u32, Vec<u32>>,
    finds: &BTreeMap<u32, BTreeSet<u32>>,
) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(s, "; whole-world discovery (mojave-convert world)");
    let _ = writeln!(s, ".procedure root body=boot");
    let _ = writeln!(s, ".procedure start body=mark");
    let _ = writeln!(s, ".procedure map_enter_p_proc body=mark");
    let _ = writeln!(s, ".entry init");
    let _ = writeln!(s, "init:");
    let _ = writeln!(s, "    global_area");
    // The bootstrap's own return value, which `boot`'s `ret` takes.
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    critical_off");
    let _ = writeln!(s, "    push.a boot");
    let _ = writeln!(s, "    jmp");
    let epilogue =
        "    push.i 0\n    v_to_r\n    drop_frame\n    r_to_v\n    restore_base\n    ret\n";
    let _ = writeln!(s, "boot:");
    let _ = writeln!(s, "    frame");
    s.push_str(epilogue);
    let _ = writeln!(s, "mark:");
    let _ = writeln!(s, "    frame");
    for (map, areas) in marks {
        let _ = writeln!(s, "    push.a not_{map}");
        let _ = writeln!(s, "    cur_map_index");
        let _ = writeln!(s, "    push.i {map}");
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        // Only an area not known yet: `mark_area_known` sets the state, and
        // state 1 again on an area entered before (2) would make every
        // later entry from the world map load its first entrance directly
        // instead of showing the town map.
        for area in areas {
            let _ = writeln!(s, "    push.a known_{map}_{area}");
            let _ = writeln!(s, "    push.i 17");
            let _ = writeln!(s, "    push.i {area}");
            let _ = writeln!(s, "    metarule");
            let _ = writeln!(s, "    push.i 0");
            let _ = writeln!(s, "    eq");
            let _ = writeln!(s, "    bz");
            let _ = writeln!(s, "    push.i 0");
            let _ = writeln!(s, "    push.i {area}");
            let _ = writeln!(s, "    push.i 1");
            let _ = writeln!(s, "    mark_area_known");
            let _ = writeln!(s, "known_{map}_{area}:");
        }
        for behind in finds.get(map).into_iter().flatten() {
            let _ = writeln!(s, "    push.i 104");
            let _ = writeln!(s, "    push.i {behind}");
            let _ = writeln!(s, "    push.i 1");
            let _ = writeln!(s, "    push.i -1");
            let _ = writeln!(s, "    metarule3");
            let _ = writeln!(s, "    pop");
        }
        let _ = writeln!(s, "not_{map}:");
    }
    s.push_str(epilogue);
    s
}

/// How often (engine steps) the discovery program's `start` runs.
pub const DISCOVERY_REPEAT: u32 = 30;

/// The partition less the maps the map stage did not build (a map with no
/// walkable hex, `crate::layer`): their stems leave their areas' maps and
/// entrances; an area left with no entrance is dropped (its maps stay, of
/// no area; its markers mark nothing). Lines for the report.
pub fn drop_unbuilt(p: &mut Partition, built: &BTreeSet<String>) -> Vec<String> {
    let mut lines = Vec::new();
    let gone: Vec<String> = p
        .maps
        .iter()
        .filter(|m| !built.contains(&m.stem))
        .map(|m| m.stem.clone())
        .collect();
    if gone.is_empty() {
        return lines;
    }
    lines.push(format!("maps of the plan not built: {}", gone.join(", ")));
    p.maps.retain(|m| built.contains(&m.stem));
    for area in &mut p.areas {
        area.maps.retain(|s| built.contains(s));
        area.entrances.retain(|s| built.contains(s));
    }
    let mut new_index: Vec<Option<usize>> = Vec::new();
    let mut kept = Vec::new();
    for area in std::mem::take(&mut p.areas) {
        if area.entrances.is_empty() {
            lines.push(format!(
                "area {} dropped: no entrance map was built",
                area.name
            ));
            new_index.push(None);
        } else {
            new_index.push(Some(kept.len()));
            kept.push(area);
        }
    }
    p.areas = kept;
    for area in &mut p.areas {
        area.satellite_of = area
            .satellite_of
            .and_then(|a| new_index.get(a).copied().flatten());
    }
    for m in &mut p.maps {
        m.area = m.area.and_then(|a| new_index.get(a).copied().flatten());
    }
    p.marker_areas = p
        .areas
        .iter()
        .enumerate()
        .flat_map(|(a, area)| area.markers.iter().map(move |m| (m.clone(), a)))
        .collect();
    lines
}

/// Where the world map puts the player down in an area (contracts 14.57).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalPoint {
    /// The area's first entrance map (file stem).
    pub stem: String,
    /// The area's map marker (form key): the source arrives at the reference
    /// it links to.
    pub marker: String,
    /// Without such a place: at the marker itself (a satellite area), else
    /// at the map's own entrance.
    pub at_marker: bool,
}

/// The map the game begins on (file stem).
pub fn start_map(plan_text: &str) -> Option<String> {
    let p: Partition = serde_json::from_str(plan_text).ok()?;
    Some(p.start)
}

/// The arrival point of every area of a plan that has a marker: what
/// `crate::layer` places before [`finish`].
pub fn arrival_points(plan_text: &str) -> Vec<ArrivalPoint> {
    let Ok(p) = serde_json::from_str::<Partition>(plan_text) else {
        return Vec::new();
    };
    p.areas
        .iter()
        .filter_map(|a| {
            let marker = a.entrance_marker.as_ref().or_else(|| a.markers.first())?;
            Some(ArrivalPoint {
                stem: a.entrances.first()?.clone(),
                marker: marker.clone(),
                at_marker: a.entrance_marker.is_some(),
            })
        })
        .collect()
}

/// The interior cells a plan builds no map of, by editor id: rooms the source
/// has, its holding cells among them.
pub fn rooms_not_built(plan_text: &str) -> Vec<String> {
    serde_json::from_str::<Partition>(plan_text)
        .map(|p| p.left_out.interiors.into_iter().map(|(c, _)| c).collect())
        .unwrap_or_default()
}

/// The name of the area each map of a plan belongs to, by the map's stem;
/// an isolated interior has none.
pub fn map_areas(plan_text: &str) -> BTreeMap<String, String> {
    let Ok(p) = serde_json::from_str::<Partition>(plan_text) else {
        return BTreeMap::new();
    };
    p.maps
        .iter()
        .filter_map(|m| Some((m.stem.clone(), p.areas.get(m.area?)?.name.clone())))
        .collect()
}

/// The marker-to-area table of a built world layer's `world-areas.json`
/// in `out` (the `sim` stage's `ShowMap` table): empty without the file.
pub fn marker_areas(out: &Path) -> BTreeMap<String, u32> {
    let Ok(text) = std::fs::read_to_string(out.join(AREAS_FILE)) else {
        return BTreeMap::new();
    };
    let Ok(file) = serde_json::from_str::<AreasFile>(&text) else {
        return BTreeMap::new();
    };
    file.areas
        .iter()
        .flat_map(|a| a.markers.iter().map(move |m| (m.clone(), a.area)))
        .collect()
}

/// Counts of a built world layer in `out` (for the report and the
/// console).
///
/// # Errors
///
/// When the layer's files cannot be read.
pub fn built_counts(out: &Path, p: &Partition) -> Result<report::BuiltCounts, ConvertError> {
    let layer = out.join("mods").join("mojave");
    let read = |rel: &str| std::fs::read(layer.join(rel));
    let mut lines = Vec::new();
    if let Ok(maps_txt) = read("data/maps.txt") {
        let mut notes = vault_formats::fallout2::text::Diagnostics::default();
        if let Ok(table) = vault_formats::fallout2::maps::MapsTable::parse(&maps_txt, &mut notes) {
            let ours: Vec<u32> = table
                .records()
                .map(|r| r.number)
                .filter(|n| *n >= p.limits.first_map)
                .collect();
            lines.push(format!(
                "maps.txt: {} layer maps, numbers {} to {} (cap 999: headroom {})",
                ours.len(),
                ours.first().copied().unwrap_or(0),
                ours.last().copied().unwrap_or(0),
                999 - i64::from(ours.last().copied().unwrap_or(0))
            ));
        }
    }
    let count_files = |dir: &Path, ext: &str| -> usize {
        fn walk(dir: &Path, ext: &str, n: &mut usize, depth: usize) {
            if depth > 6 {
                return;
            }
            let Ok(list) = std::fs::read_dir(dir) else {
                return;
            };
            for e in list.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, ext, n, depth + 1);
                } else if path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                {
                    *n += 1;
                }
            }
        }
        let mut n = 0;
        walk(dir, ext, &mut n, 0);
        n
    };
    let maps = count_files(&layer.join("maps"), "map");
    let stubs = std::fs::read_dir(layer.join("maps"))
        .map(|l| {
            l.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.len() == 12 && n.as_bytes().get(4) == Some(&b'_')
                })
                .count()
        })
        .unwrap_or(0);
    lines.push(format!("map files: {maps} ({stubs} stub maps)"));
    lines.push(format!(
        "scripts (.int): {}; prototypes (.pro): {}",
        count_files(&layer.join("scripts"), "int"),
        count_files(&layer.join("proto"), "pro")
    ));
    for gam in ["data/vault13.gam", "data/VAULT13.GAM"] {
        if let Ok(bytes) = read(gam) {
            // Read as the engine reads it (the base table's `NAME := v;`
            // rows and the simulation stage's `NAME = v;` rows alike).
            match vault_formats::gam::GamFile::parse(
                &bytes,
                vault_formats::gam::GamSection::Campaign,
            ) {
                Ok(file) => lines.push(format!("{gam}: {} globals", file.values.len())),
                Err(e) => lines.push(format!("{gam}: does not parse ({e})")),
            }
            break;
        }
    }
    if let Ok(text) = std::fs::read_to_string(out.join("map-placements.json"))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
    {
        let n = |k: &str| value.get(k).and_then(|v| v.as_array()).map_or(0, Vec::len);
        lines.push(format!(
            "placement index: {} placed objects, {} references left off, {} markers",
            n("placed"),
            n("unplaced"),
            n("markers")
        ));
    }
    if let Ok(text) = std::fs::read_to_string(out.join(AREAS_FILE))
        && let Ok(file) = serde_json::from_str::<AreasFile>(&text)
    {
        lines.push(format!(
            "city.txt: {} areas, [Area {}] to [Area {}] (cap 999), {} entrances",
            file.areas.len(),
            file.areas.first().map_or(0, |a| a.area),
            file.areas.last().map_or(0, |a| a.area),
            file.areas.iter().map(|a| a.entrances.len()).sum::<usize>()
        ));
    }
    // The map stage's own account of the world (`## World areas`), and
    // every link written without a way back, with why (`## Layer`).
    if let Ok(text) = std::fs::read_to_string(out.join("map-report.md")) {
        if let Some((_, rest)) = text.split_once("\n## World areas\n") {
            for line in rest.lines().take_while(|l| !l.starts_with("## ")) {
                if let Some(item) = line.strip_prefix("- ") {
                    lines.push(format!("map stage: {item}"));
                }
            }
        }
        let one_way: Vec<&str> = text
            .lines()
            .take_while(|l| !l.starts_with("# Map `"))
            .filter(|l| {
                (l.starts_with("- door ") || l.starts_with("- stairs ") || l.starts_with("- seam "))
                    && l.contains("; ONE WAY")
            })
            .filter_map(|l| l.strip_prefix("- "))
            .collect();
        lines.push(format!(
            "links written one way (no exit grid of the destination elevation leads back): {}",
            one_way.len()
        ));
        for line in one_way {
            lines.push(format!("one way: {line}"));
        }
    }
    let retries = read_excluded(out);
    for (stem, error) in &retries.flattened {
        lines.push(format!(
            "built on one elevation after the map stage failed on it: {stem}: {error}"
        ));
    }
    for (stem, error) in &retries.left_out {
        lines.push(format!(
            "left out after its one-elevation build failed too: {stem}: {error}"
        ));
    }
    if let Some(vidx) = voice::read_world_voice_index(out) {
        let total: u64 = vidx.plugins.values().map(|p| p.total_responses).sum();
        let voiced: u64 = vidx.plugins.values().map(|p| p.voiced_responses).sum();
        lines.push(format!(
            "voice index: {voiced}/{total} source response lines voiced ({} indexed INFO responses)",
            vidx.responses.len()
        ));
    }
    if let Some(audio) = voice::read_world_audio_summary(out) {
        lines.push(format!(
            "audio files: {} speech .ogg ({} copied, {} reused), {} narrator .ogg ({} single, {} chained, {} reused, {} missing), {} music ({} .ogg, {} .mp3, {} reused, {} skipped)",
            audio.voice.matched,
            audio.voice.copied,
            audio.voice.reused,
            audio.narration.copied_single + audio.narration.chained + audio.narration.reused,
            audio.narration.copied_single,
            audio.narration.chained,
            audio.narration.reused,
            audio.narration.missing,
            audio.music.copied_ogg + audio.music.copied_mp3 + audio.music.reused,
            audio.music.copied_ogg,
            audio.music.copied_mp3,
            audio.music.reused,
            audio.music.missing
        ));
    }
    Ok(report::BuiltCounts { lines })
}

/// Appends the build's counts to `<out>/world-report.md`, replacing an
/// earlier build's section.
///
/// # Errors
///
/// When the report cannot be read or written.
pub fn append_build(out: &Path, counts: &report::BuiltCounts) -> Result<(), ConvertError> {
    let path = out.join(REPORT_FILE);
    let text = std::fs::read_to_string(&path).map_err(io(&path))?;
    let head = text
        .split_once("\n## Built layer\n")
        .map_or(text.as_str(), |(h, _)| h)
        .trim_end()
        .to_owned();
    let mut out_text = head;
    out_text.push_str("\n\n## Built layer\n\n");
    for l in &counts.lines {
        out_text.push_str(&format!("- {l}\n"));
    }
    std::fs::write(&path, out_text).map_err(io(&path))
}
