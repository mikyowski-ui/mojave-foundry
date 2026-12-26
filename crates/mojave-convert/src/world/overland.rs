//! Optional stacked `SPEC-025` seamless overland walking layer
//! (`mods/<game>-overland`, Wave N+6 Mode 1).
//!
//! Builds a contiguous lattice of exterior Fallout 2 `.map` tiles stepped on
//! the engine's exact `112`-column × `110`-row camera-box lattice
//! (`col ∈ 45..=155`, `row ∈ 45..=154`), joined along reciprocal cardinal
//! 1-hex-outside exit-grid strips (`row 44` North, `row 155` South, `col 44`
//! East, `col 156` West) with `to_hex = 0` (`SPEC-025` aligned crossing
//! sentinel) and top-level `[[seamless_edges]]` registrations validated by
//! `vault_formats::mod_manifest::ModManifest::parse`.
//!
//! Base `mods/mojave` is never modified: players mount `mods/<game>-overland`
//! above `mods/mojave` (and optionally above `mods/<game>-hd-worldmap`) via
//! `load_order.toml`. When `--world-out` points to a built base world, the
//! overland layer starts its map numbers cleanly past every existing layer's
//! `data/maps.txt` and stamps radius-2 entrance exit-grid rings into every
//! base-world exterior map whose centre falls inside an overland tile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use map_builder::CardinalSide;
use mir::GameVariant;
use serde::Deserialize;
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::fallout2::text::Diagnostics;
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::mod_manifest::{MOD_API, ModManifest};
use vault_formats::{GameProfile, HexGrid};

use crate::config::ConvertError;

use super::slides::TextureSource;

/// Source units per hex at default calibration (`140` units per 2×2 floor square).
pub const DEFAULT_HEX_UNITS: f32 = 70.0;
/// Source-space East-West step between adjacent seamless overland tiles
/// (`112` hex columns × `70` units/hex = `7,840` source units).
pub const TILE_STEP_X: f32 = 112.0 * DEFAULT_HEX_UNITS;
/// Source-space North-South step between adjacent seamless overland tiles
/// (`110` hex rows × `70` units/hex = `7,700` source units).
pub const TILE_STEP_Y: f32 = 110.0 * DEFAULT_HEX_UNITS;
/// Centre entry hex of each overland tile (`col 100, row 100`).
pub const TILE_ENTRY_HEX: i32 = 100 + 200 * 100;
/// Exit-grid prototype PID (`0x0500_0010`).
const EXIT_GRID_PID: u32 = 0x0500_0010;
/// Art category index for `art/misc/`.
const MISC_CATEGORY: u8 = 5;
/// Stock Fallout 2 `misc.lst` exit-grid marker row.
const EXIT_GRID_ART_ROW: u32 = 1;
/// Map number `-2` opens the world map on exit grids.
const WORLD_MAP_EXIT: i32 = -2;
/// Radius of a base-world location entrance ring stamped on an overland tile.
const LOCATION_RING_RADIUS: i32 = 2;

/// Landscape `.dds` texture candidates tiled into overland Target B ground
/// backdrops (in preference order, with deterministic procedural fallback).
const FO3_LANDSCAPE_TEXTURES: [&str; 4] = [
    r"textures\landscape\dirtwasteland01.dds",
    r"textures\landscape\groundlitter01.dds",
    r"textures\landscape\rockwasteland01.dds",
    r"textures\landscape\dirt01.dds",
];

const FNV_LANDSCAPE_TEXTURES: [&str; 4] = [
    r"textures\landscape\nv_dirt01.dds",
    r"textures\landscape\nv_sand01.dds",
    r"textures\landscape\dirtwasteland01.dds",
    r"textures\landscape\rockcanyon01.dds",
];

/// Configuration for [`build_overland_layer`].
#[derive(Debug, Clone, PartialEq)]
pub struct OverlandOptions {
    /// Grid dimensions `[columns_west_to_east, rows_north_to_south]`.
    /// Defaults to `[2, 2]`.
    pub grid: [u16; 2],
    /// Optional explicit source-space centre `[x, y]` of the grid.
    pub center_source: Option<[f32; 2]>,
    /// Optional area/map name filter resolved from `<world_out>/world-plan.json`
    /// when `center_source` is `None`.
    pub around_area: Option<String>,
    /// Skip Target B `.bkd`/`.bkc` ground backdrops (blank-floor logic-only).
    pub logic_only: bool,
    /// Optional built base world directory (`<out>` containing `mods/mojave/`
    /// and `world-plan.json`).
    pub world_out: Option<PathBuf>,
    /// Manifest `id` of the optional layer (`[a-z0-9_-]`, 1..=32 bytes).
    pub mod_id: String,
    /// Human-readable manifest `name`.
    pub mod_name: String,
    /// Version written to `vault-mod.toml`.
    pub mod_version: String,
    /// `SPEC-025` arrival inset in hexes (default `2`).
    pub arrival_inset: u8,
    /// `SPEC-025` neighbor preload margin in hexes (default `18`).
    pub preload_margin: u8,
    /// `SPEC-025` neighbor floor skirt width in hexes (default `12`).
    pub skirt_hexes: u8,
}

impl Default for OverlandOptions {
    fn default() -> Self {
        Self {
            grid: [2, 2],
            center_source: None,
            around_area: None,
            logic_only: false,
            world_out: None,
            mod_id: "overland".into(),
            mod_name: "Seamless Overland".into(),
            mod_version: "0.1.0".into(),
            arrival_inset: 2,
            preload_margin: 18,
            skirt_hexes: 12,
        }
    }
}

/// One exterior location from a base world linked into an overland tile.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkedLocation {
    /// Base-world map stem (e.g. `"goodspri"`).
    pub stem: String,
    /// Display label.
    pub label: String,
    /// Source-space centre `[x, y]`.
    pub centre: [f32; 2],
    /// Registered map number in the base world's `data/maps.txt`.
    pub map_number: i32,
    /// Base map header entry hex.
    pub entry_hex: i32,
    /// Base map header entry elevation.
    pub entry_elevation: u8,
}

/// One planned tile in the seamless overland grid.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlandTile {
    pub gx: u16,
    pub gy: u16,
    /// Deterministic 8.3-safe map stem (`ov{:02x}{:02x}`, 6 ASCII bytes).
    pub stem: String,
    /// Registered `data/maps.txt` number.
    pub map_number: u32,
    /// Source-space centre `[x, y]` of this tile.
    pub centre: [f32; 2],
    /// Reciprocal joined borders `(side, neighbor_map_number)`.
    pub borders: Vec<(CardinalSide, u32)>,
    /// Base-world exterior locations linked onto this tile.
    pub locations: Vec<LinkedLocation>,
}

/// Summary of a built optional seamless overland layer.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlandReport {
    pub grid: [u16; 2],
    pub center_source: [f32; 2],
    pub tiles: Vec<OverlandTile>,
    pub seamless_edges: usize,
    pub linked_locations: usize,
    pub painted_backdrops: usize,
    pub first_map_number: u32,
}

/// Result of [`build_overland_layer`].
pub struct BuiltOverland {
    pub layer: emit::ModLayer,
    pub report: OverlandReport,
}

#[derive(Debug, Deserialize)]
struct PlanJson {
    #[serde(default)]
    areas: Vec<PlanAreaJson>,
    #[serde(default)]
    maps: Vec<PlanMapJson>,
}

#[derive(Debug, Deserialize)]
struct PlanAreaJson {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    editor_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PlanMapJson {
    stem: String,
    #[serde(default)]
    worldspace: Option<String>,
    #[serde(default)]
    centre: Option<[f32; 2]>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    area: Option<usize>,
}

fn fail(reason: impl Into<String>) -> ConvertError {
    ConvertError::stage("overland", reason.into())
}

/// Deterministic 8.3-safe overland tile stem (`ovXXYY`, 6 ASCII bytes).
pub fn tile_stem(gx: u16, gy: u16) -> String {
    format!("ov{gx:02x}{gy:02x}")
}

/// Parse a `ColsxRows` grid string such as `"2x2"` or `"4x3"`.
pub fn parse_grid(spec: &str) -> Result<[u16; 2], String> {
    let lower = spec.trim().to_ascii_lowercase();
    let (w, h) = lower
        .split_once('x')
        .ok_or_else(|| format!("invalid grid '{spec}': expected <cols>x<rows>, e.g. 2x2"))?;
    let cols: u16 = w
        .trim()
        .parse()
        .map_err(|_| format!("invalid grid columns '{w}' in '{spec}'"))?;
    let rows: u16 = h
        .trim()
        .parse()
        .map_err(|_| format!("invalid grid rows '{h}' in '{spec}'"))?;
    if cols == 0 || rows == 0 || cols > 64 || rows > 64 {
        return Err(format!(
            "grid {cols}x{rows} out of supported range 1..=64 per axis"
        ));
    }
    Ok([cols, rows])
}

/// Load the highest-numbered `data/maps.txt` across `<world_out>/mods/*/data/maps.txt`
/// (so stacking above both `mods/mojave` and `mods/<game>-hd-worldmap` preserves
/// every existing map number), falling back to `f2_maps_txt`.
pub fn select_base_maps_txt(
    world_out: Option<&Path>,
    f2_maps_txt: &[u8],
) -> Result<(Vec<u8>, u32), ConvertError> {
    let mut best_bytes = f2_maps_txt.to_vec();
    let mut best_max = max_map_number(f2_maps_txt)?;

    if let Some(root) = world_out {
        let mods_dir = root.join("mods");
        if let Ok(entries) = std::fs::read_dir(&mods_dir) {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path().join("data").join("maps.txt"))
                .filter(|p| p.is_file())
                .collect();
            paths.sort();
            for path in paths {
                // Skip any pre-existing overland layer's own maps.txt on re-runs.
                if path
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.ends_with("-overland"))
                {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && let Ok(max_num) = max_map_number(&bytes)
                    && max_num >= best_max
                {
                    best_max = max_num;
                    best_bytes = bytes;
                }
            }
        }
    }

    Ok((best_bytes, best_max))
}

fn max_map_number(maps_txt: &[u8]) -> Result<u32, ConvertError> {
    let mut notes = Diagnostics::default();
    let table =
        MapsTable::parse(maps_txt, &mut notes).map_err(|e| fail(format!("parse maps.txt: {e}")))?;
    Ok(table.records().map(|r| r.number).max().unwrap_or(0))
}

/// Discover base-world exterior locations and optional anchor centre from
/// `<world_out>/world-plan.json` and `<world_out>/mods/mojave/`.
fn discover_base_locations(
    world_out: &Path,
    base_maps_txt: &[u8],
    around_area: Option<&str>,
) -> Result<(Option<[f32; 2]>, Vec<LinkedLocation>), ConvertError> {
    let plan_path = world_out.join("world-plan.json");
    if !plan_path.is_file() {
        return Ok((None, Vec::new()));
    }
    let text = std::fs::read_to_string(&plan_path)
        .map_err(|e| fail(format!("read {}: {e}", plan_path.display())))?;
    let plan: PlanJson = serde_json::from_str(&text)
        .map_err(|e| fail(format!("parse {}: {e}", plan_path.display())))?;

    let mut notes = Diagnostics::default();
    let table = MapsTable::parse(base_maps_txt, &mut notes)
        .map_err(|e| fail(format!("parse base maps.txt: {e}")))?;
    let mut by_stem: BTreeMap<String, u32> = BTreeMap::new();
    for rec in table.records() {
        let stem = rec
            .stem
            .trim_end_matches(".map")
            .trim_end_matches(".MAP")
            .to_ascii_lowercase();
        if !stem.is_empty() {
            by_stem.insert(stem, rec.number);
        }
    }

    let maps_dir = world_out.join("mods").join("mojave").join("maps");
    let needle = around_area.map(|s| s.trim().to_ascii_lowercase());
    let mut matched_centre: Option<[f32; 2]> = None;
    let mut fallback_centre: Option<[f32; 2]> = None;
    let mut locations = Vec::new();

    for m in &plan.maps {
        let Some(centre) = m.centre else {
            continue;
        };
        let is_main_ext = m
            .worldspace
            .as_deref()
            .is_some_and(|w| !w.is_empty() && !w.eq_ignore_ascii_case("interior"));
        if !is_main_ext {
            continue;
        }
        if fallback_centre.is_none() {
            fallback_centre = Some(centre);
        }
        if matched_centre.is_none()
            && let Some(ref q) = needle
        {
            let area_hit = m
                .area
                .and_then(|idx| plan.areas.get(idx))
                .is_some_and(|area| {
                    area.name
                        .as_deref()
                        .is_some_and(|n| n.to_ascii_lowercase().contains(q))
                        || area
                            .editor_id
                            .as_deref()
                            .is_some_and(|e| e.to_ascii_lowercase().contains(q))
                });
            let hit = m.stem.to_ascii_lowercase().contains(q)
                || m.label
                    .as_deref()
                    .is_some_and(|l| l.to_ascii_lowercase().contains(q))
                || area_hit;
            if hit {
                matched_centre = Some(centre);
            }
        }
        let stem_lower = m.stem.to_ascii_lowercase();
        let Some(&map_number) = by_stem.get(&stem_lower) else {
            continue;
        };
        let map_path = maps_dir.join(format!("{stem_lower}.map"));
        let (entry_hex, entry_elevation) = read_map_entry(&map_path).unwrap_or((TILE_ENTRY_HEX, 0));
        locations.push(LinkedLocation {
            stem: stem_lower,
            label: m.label.clone().unwrap_or_else(|| m.stem.clone()),
            centre,
            map_number: map_number as i32,
            entry_hex,
            entry_elevation,
        });
    }

    Ok((matched_centre.or(fallback_centre), locations))
}

fn read_map_entry(path: &Path) -> Option<(i32, u8)> {
    let bytes = std::fs::read(path).ok()?;
    let map = MapFile::parse_for(&bytes, &emit::ProtoSet::new(), GameProfile::Fallout2).ok()?;
    let hex = map.header.entry_hex.clamp(1, 39_999);
    let elev = map.header.entry_elevation.min(2);
    Some((hex, elev))
}

/// Build the additive optional `SPEC-025` seamless overland mod layer.
pub fn build_overland_layer(
    game: GameVariant,
    source: Option<&TextureSource>,
    palette_bytes: &[u8],
    palette_map: &quantize::PaletteMap,
    f2_maps_txt: &[u8],
    options: &OverlandOptions,
) -> Result<BuiltOverland, ConvertError> {
    let [cols, rows] = options.grid;
    if cols == 0 || rows == 0 || cols > 64 || rows > 64 {
        return Err(fail(format!(
            "grid {cols}x{rows} out of supported range 1..=64 per axis"
        )));
    }

    let (base_maps_txt, base_max) =
        select_base_maps_txt(options.world_out.as_deref(), f2_maps_txt)?;
    let first_map_number = (base_max + 1).max(66);

    let (discovered_centre, base_locations) = match options.world_out.as_deref() {
        Some(dir) => discover_base_locations(dir, &base_maps_txt, options.around_area.as_deref())?,
        None => (None, Vec::new()),
    };
    let center_source = options
        .center_source
        .or(discovered_centre)
        .unwrap_or([0.0, 0.0]);

    // Plan the contiguous West->East (gx), North->South (gy) tile lattice.
    let mut tiles: Vec<OverlandTile> = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    let mut map_num_at: BTreeMap<(u16, u16), u32> = BTreeMap::new();
    let half_x = (f32::from(cols) - 1.0) * 0.5;
    let half_y = (f32::from(rows) - 1.0) * 0.5;
    let mut next_num = first_map_number;

    for gy in 0..rows {
        for gx in 0..cols {
            let num = next_num;
            next_num += 1;
            map_num_at.insert((gx, gy), num);
            let cx = center_source[0] + (f32::from(gx) - half_x) * TILE_STEP_X;
            let cy = center_source[1] - (f32::from(gy) - half_y) * TILE_STEP_Y;
            tiles.push(OverlandTile {
                gx,
                gy,
                stem: tile_stem(gx, gy),
                map_number: num,
                centre: [cx, cy],
                borders: Vec::new(),
                locations: Vec::new(),
            });
        }
    }

    // Wire reciprocal cardinal borders (`gx` grows East, `gy` grows South).
    let mut seamless_edges_toml = String::new();
    let mut seamless_edges = 0usize;
    for tile in &mut tiles {
        let mut neighbors = Vec::new();
        if tile.gy > 0 {
            neighbors.push((CardinalSide::North, map_num_at[&(tile.gx, tile.gy - 1)]));
        }
        if tile.gy + 1 < rows {
            neighbors.push((CardinalSide::South, map_num_at[&(tile.gx, tile.gy + 1)]));
        }
        if tile.gx + 1 < cols {
            neighbors.push((CardinalSide::East, map_num_at[&(tile.gx + 1, tile.gy)]));
        }
        if tile.gx > 0 {
            neighbors.push((CardinalSide::West, map_num_at[&(tile.gx - 1, tile.gy)]));
        }
        for &(side, to_map) in &neighbors {
            seamless_edges_toml.push_str(&format!(
                "\n[[seamless_edges]]\n\
                 from_map = {}\n\
                 from_elevation = 0\n\
                 side = \"{}\"\n\
                 to_map = {}\n\
                 to_elevation = 0\n\
                 axis_offset = 0\n\
                 arrival_inset = {}\n\
                 preload_margin = {}\n\
                 skirt_hexes = {}\n",
                tile.map_number,
                side.as_str(),
                to_map,
                options.arrival_inset,
                options.preload_margin,
                options.skirt_hexes,
            ));
            seamless_edges += 1;
        }
        tile.borders = neighbors;
    }

    // Assign any base-world exterior locations whose centre falls inside a tile.
    let mut linked_locations = 0usize;
    for loc in &base_locations {
        let mut best: Option<(usize, f32)> = None;
        for (idx, tile) in tiles.iter().enumerate() {
            let dx = (loc.centre[0] - tile.centre[0]).abs();
            let dy = (loc.centre[1] - tile.centre[1]).abs();
            if dx <= TILE_STEP_X * 0.5 && dy <= TILE_STEP_Y * 0.5 {
                let d2 = dx * dx + dy * dy;
                if best.is_none_or(|(_, b)| d2 < b) {
                    best = Some((idx, d2));
                }
            }
        }
        if let Some((idx, _)) = best {
            tiles[idx].locations.push(loc.clone());
            linked_locations += 1;
        }
    }

    // Build and validate ModManifest with all `[[seamless_edges]]` rows through
    // `vault_formats` before constructing `emit::ModLayer`.
    let manifest_toml = format!(
        "name = {:?}\nid = {:?}\napi = {}\nversion = {:?}\n{}",
        options.mod_name, options.mod_id, MOD_API, options.mod_version, seamless_edges_toml
    );
    let manifest = ModManifest::parse(&manifest_toml)
        .map_err(|e| fail(format!("validate overland manifest: {e}")))?;
    let mut layer = emit::ModLayer::from_manifest(manifest)
        .map_err(|e| fail(format!("create overland ModLayer: {e}")))?;

    // Pre-quantize one tileable landscape swatch once for fast Target B backdrops.
    let backdrop_swatch = if options.logic_only {
        None
    } else {
        Some(build_landscape_swatch(game, source, palette_map)?)
    };

    let exit_fid = emit::art_fid(MISC_CATEGORY, EXIT_GRID_ART_ROW)
        .map_err(|e| fail(format!("exit FID: {e}")))?;
    let exit_flags = emit::proto::ObjectFlags::DECAL.bits();

    let mut base_notes = Diagnostics::default();
    let _ = MapsTable::parse(&base_maps_txt, &mut base_notes)
        .map_err(|e| fail(format!("parse base maps.txt: {e}")))?;
    let crlf = base_maps_txt.windows(2).any(|w| w == b"\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut maps_out = base_maps_txt.clone();
    if !maps_out.is_empty() && !maps_out.ends_with(b"\n") {
        maps_out.extend_from_slice(eol.as_bytes());
    }

    let mut painted_backdrops = 0usize;
    let all_sides = [
        CardinalSide::North,
        CardinalSide::South,
        CardinalSide::East,
        CardinalSide::West,
    ];

    for tile in &tiles {
        if let Some(swatch) = &backdrop_swatch {
            write_tile_backdrop(&mut layer, tile, swatch, palette_bytes)?;
            painted_backdrops += 1;
        }

        let mut map = emit::map::empty_map(
            &tile.stem.to_ascii_uppercase(),
            tile.map_number as i32,
            TILE_ENTRY_HEX,
        )
        .map_err(|e| fail(format!("empty overland map {}: {e}", tile.stem)))?;

        let mut objects = Vec::new();
        let mut next_id = 1u32;
        let mut used_hexes = BTreeSet::new();

        // 1. Joined borders: `SPEC-025` `to_hex = 0` strips; unjoined outer
        //    borders: world-map exits (`to_map = -2, to_hex = -1`).
        let joined: BTreeMap<CardinalSide, u32> = tile.borders.iter().copied().collect();
        for side in all_sides {
            let (dest_map, dest_hex) = match joined.get(&side) {
                Some(&neighbor) => (neighbor as i32, 0),
                None => (WORLD_MAP_EXIT, -1),
            };
            for hex in side.strip_hexes() {
                if !used_hexes.insert(hex) {
                    continue;
                }
                let mut obj =
                    emit::map::plain_object(next_id, EXIT_GRID_PID, exit_fid, hex, 0, exit_flags);
                next_id += 1;
                obj.state = ObjectState::Other {
                    word: 0,
                    detail: ObjectDetail::ExitGrid {
                        map: dest_map,
                        hex: dest_hex,
                        elevation: 0,
                        orientation: 0,
                    },
                };
                objects.push(obj);
            }
        }

        // 2. Base-world exterior location entrance rings inside this tile.
        for loc in &tile.locations {
            let hex_center = location_hex_on_tile(tile, loc);
            let ring = map_builder::exits::hexes_around(hex_center, LOCATION_RING_RADIUS, true);
            for hex in ring {
                if hex == TILE_ENTRY_HEX
                    || !map_builder::inside_view_border(hex)
                    || !used_hexes.insert(hex)
                {
                    continue;
                }
                let mut obj =
                    emit::map::plain_object(next_id, EXIT_GRID_PID, exit_fid, hex, 0, exit_flags);
                next_id += 1;
                obj.state = ObjectState::Other {
                    word: 0,
                    detail: ObjectDetail::ExitGrid {
                        map: loc.map_number,
                        hex: loc.entry_hex,
                        elevation: i32::from(loc.entry_elevation),
                        orientation: 0,
                    },
                };
                objects.push(obj);
            }
        }

        map.objects.total = objects.len();
        map.objects.elevations[0] = objects;
        let map_bytes = map
            .write()
            .map_err(|e| fail(format!("serialize overland map {}: {e}", tile.stem)))?;
        let parsed_map =
            MapFile::parse_for(&map_bytes, &emit::ProtoSet::new(), GameProfile::Fallout2)
                .map_err(|e| fail(format!("verify overland map {}: {e}", tile.stem)))?;
        if parsed_map.objects.elevations[0].is_empty() {
            return Err(fail(format!(
                "overland map {} wrote 0 exit grids",
                tile.stem
            )));
        }

        let file_name = format!("{}.map", tile.stem);
        layer
            .insert(&format!("maps/{file_name}"), map_bytes)
            .map_err(|e| fail(format!("insert maps/{file_name}: {e}")))?;
        layer
            .register_map(&file_name, tile.map_number)
            .map_err(|e| fail(format!("register {file_name}: {e}")))?;

        let lookup = format!("Overland {} {}", tile.gx, tile.gy);
        let block = format!(
            "{eol}[Map {:03}]{eol}\
             lookup_name={lookup}{eol}\
             map_name={}{eol}\
             saved=Yes{eol}\
             dead_bodies_age=Yes{eol}\
             can_rest_here=Yes,Yes,Yes{eol}",
            tile.map_number, tile.stem,
        );
        maps_out.extend_from_slice(block.as_bytes());
    }

    let mut out_notes = Diagnostics::default();
    let parsed_table = MapsTable::parse(&maps_out, &mut out_notes)
        .map_err(|e| fail(format!("parse updated maps.txt: {e}")))?;
    for tile in &tiles {
        if parsed_table.get(tile.map_number as i32).is_none() {
            return Err(fail(format!(
                "overland map {} missing from maps.txt after parse",
                tile.map_number
            )));
        }
    }
    if out_notes.0.len() > base_notes.0.len() {
        let added: Vec<String> = out_notes.0[base_notes.0.len()..]
            .iter()
            .map(|d| format!("{d:?}"))
            .collect();
        return Err(fail(format!(
            "overland maps.txt added {} new diagnostic(s): {}",
            added.len(),
            added.join("; ")
        )));
    }
    layer
        .insert("data/maps.txt", maps_out)
        .map_err(|e| fail(format!("insert data/maps.txt: {e}")))?;

    Ok(BuiltOverland {
        layer,
        report: OverlandReport {
            grid: [cols, rows],
            center_source,
            tiles,
            seamless_edges,
            linked_locations,
            painted_backdrops,
            first_map_number,
        },
    })
}

/// Map a base-world exterior location's `[x, y]` offset inside `tile` onto an
/// interior hex strictly clear of the border strips (`col 52..=148, row 52..=147`).
fn location_hex_on_tile(tile: &OverlandTile, loc: &LinkedLocation) -> i32 {
    let dx = (loc.centre[0] - tile.centre[0]) / DEFAULT_HEX_UNITS;
    let dy = (tile.centre[1] - loc.centre[1]) / DEFAULT_HEX_UNITS;
    // In Fallout 2 hexes, East decreases col (toward 45) and South increases row (toward 154).
    let col = (100.0 - dx).round().clamp(52.0, 148.0) as i32;
    let row = (100.0 + dy).round().clamp(52.0, 147.0) as i32;
    let hex = col + 200 * row;
    if hex == TILE_ENTRY_HEX {
        (col + 4).min(148) + 200 * row
    } else {
        hex
    }
}

struct Swatch {
    width: usize,
    height: usize,
    indices: Vec<u8>,
}

fn build_landscape_swatch(
    game: GameVariant,
    source: Option<&TextureSource>,
    palette_map: &quantize::PaletteMap,
) -> Result<Swatch, ConvertError> {
    let static_map = palette_map
        .capped(quantize::LAST_STATIC_INDEX)
        .map_err(|e| fail(format!("cap palette map for overland: {e}")))?;
    let candidates = match game {
        GameVariant::Fallout3 => &FO3_LANDSCAPE_TEXTURES[..],
        GameVariant::FalloutNewVegas => &FNV_LANDSCAPE_TEXTURES[..],
    };
    let decoded = if let Some(src) = source {
        let mut found = None;
        for &path in candidates {
            if let Some(img) = src.decode_dds(path)? {
                found = Some(img);
                break;
            }
        }
        found
    } else {
        None
    };

    let (w, h, rgba) = match decoded {
        Some(img) if img.width > 0 && img.height > 0 => {
            // Downsample large 1024+ textures to 256×256 so swatch quantization is instant.
            let target_w = img.width.min(256);
            let target_h = img.height.min(256);
            let mut out = vec![0u8; (target_w * target_h * 4) as usize];
            for y in 0..target_h {
                let sy = ((u64::from(y) * u64::from(img.height)) / u64::from(target_h)) as usize;
                for x in 0..target_w {
                    let sx = ((u64::from(x) * u64::from(img.width)) / u64::from(target_w)) as usize;
                    let src_i = (sy * img.width as usize + sx) * 4;
                    let dst_i = (y * target_w + x) as usize * 4;
                    out[dst_i] = img.rgba[src_i];
                    out[dst_i + 1] = img.rgba[src_i + 1];
                    out[dst_i + 2] = img.rgba[src_i + 2];
                    out[dst_i + 3] = 255;
                }
            }
            (target_w as usize, target_h as usize, out)
        }
        _ => {
            // Deterministic arid dirt/sand fallback swatch (128×128).
            let (w, h) = (128usize, 128usize);
            let base = match game {
                GameVariant::Fallout3 => [98i32, 92, 74],
                GameVariant::FalloutNewVegas => [138i32, 114, 78],
            };
            let mut out = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let hash = ((x as u32)
                        .wrapping_mul(374_761_393)
                        .wrapping_add((y as u32).wrapping_mul(668_265_263)))
                        ^ ((x ^ y) as u32).wrapping_mul(1_274_126_177);
                    let delta = ((hash >> 24) as i32 & 31) - 16;
                    let i = (y * w + x) * 4;
                    out[i] = (base[0] + delta).clamp(0, 255) as u8;
                    out[i + 1] = (base[1] + delta).clamp(0, 255) as u8;
                    out[i + 2] = (base[2] + delta).clamp(0, 255) as u8;
                    out[i + 3] = 255;
                }
            }
            (w, h, out)
        }
    };

    let indices = quantize::quantize(
        &rgba,
        w as u32,
        h as u32,
        &static_map,
        quantize::Dither::ordered(),
    )
    .map_err(|e| fail(format!("quantize overland swatch: {e}")))?;

    Ok(Swatch {
        width: w,
        height: h,
        indices,
    })
}

/// Paint a compact Target B ground backdrop centered on the tile's active
/// camera-box region (`col 45..=155 × row 45..=154`).
fn write_tile_backdrop(
    layer: &mut emit::ModLayer,
    tile: &OverlandTile,
    swatch: &Swatch,
    palette_bytes: &[u8],
) -> Result<(), ConvertError> {
    let grid = HexGrid::default();
    let corners = [
        45 + 200 * 45,
        155 + 200 * 45,
        45 + 200 * 154,
        155 + 200 * 154,
    ];
    let mut min_x = i64::MAX;
    let mut min_y = i64::MAX;
    let mut max_x = i64::MIN;
    let mut max_y = i64::MIN;
    for hex in corners {
        let p = grid
            .hex_center(hex)
            .map_err(|e| fail(format!("hex_center({hex}): {e}")))?;
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let pad_x = 32i64;
    let pad_y = 24i64;
    let origin = [(min_x - pad_x) as i32, (min_y - pad_y) as i32];
    let width = ((max_x - min_x) + 2 * pad_x).max(64) as u32;
    let height = ((max_y - min_y) + 2 * pad_y).max(64) as u32;

    // Offset swatch phase by tile coordinates so terrain reads continuously across tiles.
    let ox = (usize::from(tile.gx) * 73) % swatch.width;
    let oy = (usize::from(tile.gy) * 59) % swatch.height;
    let mut colour = vec![0u8; (width as usize) * (height as usize)];
    for y in 0..height as usize {
        let sy = (y + oy) % swatch.height;
        let dst_row = &mut colour[y * (width as usize)..(y + 1) * (width as usize)];
        let src_row = &swatch.indices[sy * swatch.width..(sy + 1) * swatch.width];
        for (x, px) in dst_row.iter_mut().enumerate() {
            *px = src_row[(x + ox) % swatch.width];
        }
    }

    emit::backdrop::write(
        layer,
        &tile.stem,
        emit::backdrop::DEFAULT_CHUNK_SIZE,
        palette_bytes,
        &[emit::backdrop::ElevationPlanes {
            elevation: 0,
            origin,
            width,
            height,
            colour: &colour,
            depth: &[],
            fade: &[],
            suppress: vault_formats::backdrop::Suppression::None,
            under_floor: &[],
        }],
    )
    .map_err(|e| fail(format!("write overland backdrop {}: {e}", tile.stem)))?;
    Ok(())
}

/// Append `layer_rel` (e.g. `"mods/fnv-overland"`) to `<world_out>/load_order.toml`
/// if not already present, creating the file with `["mods/mojave", layer_rel]`
/// if absent.
pub fn update_load_order(world_out: &Path, layer_rel: &str) -> Result<PathBuf, ConvertError> {
    add_to_load_order(world_out, layer_rel, true)
}

/// [`update_load_order`], with the new layer switched on or off. What the
/// file says of a layer it already lists stays, on or off. A file with a
/// layer that is off is written with one `[[layer]]` table each, as the
/// engine's launcher writes it.
pub fn add_to_load_order(
    world_out: &Path,
    layer_rel: &str,
    enabled: bool,
) -> Result<PathBuf, ConvertError> {
    let path = world_out.join("load_order.toml");
    let row = |path: &str| {
        let path = toml::Value::String(path.to_owned());
        toml::Table::from_iter([("path".to_owned(), path)])
    };
    let mut layers: Vec<toml::Table> = Vec::new();
    if path.is_file() {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| fail(format!("read {}: {e}", path.display())))?;
        let val: toml::Table =
            toml::from_str(&text).map_err(|e| fail(format!("parse {}: {e}", path.display())))?;
        let list = |key: &str| {
            val.get(key)
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
        };
        layers.extend(list("layers").filter_map(|item| item.as_str().map(row)));
        layers.extend(list("layer").filter_map(|item| item.as_table().cloned()));
    }
    if layers.is_empty() {
        layers.push(row("mods/mojave"));
    }
    let named = |table: &toml::Table| table.get("path").and_then(|p| p.as_str()) == Some(layer_rel);
    if !layers.iter().any(named) {
        let mut new = row(layer_rel);
        if !enabled {
            new.insert("enabled".to_owned(), toml::Value::Boolean(false));
        }
        layers.push(new);
    }
    let mut content = "# Generated by `mojave-convert`\n".to_owned();
    if layers.iter().all(|table| table.len() == 1) {
        let paths = layers.iter().filter_map(|t| t.get("path")?.as_str());
        let quoted: Vec<String> = paths.map(|l| format!("{l:?}")).collect();
        content += &format!("layers = [{}]\n", quoted.join(", "));
    } else {
        for table in &layers {
            content += &format!("\n[[layer]]\n{table}");
        }
    }
    std::fs::write(&path, content).map_err(|e| fail(format!("write {}: {e}", path.display())))?;
    Ok(path)
}

/// CLI options for `mojave-convert overland`.
#[derive(Debug, Clone)]
pub struct OverlandCliOptions {
    pub install: crate::source::Install,
    pub f2: PathBuf,
    pub out: PathBuf,
    pub world_out: Option<PathBuf>,
    pub around: Option<String>,
    pub grid: [u16; 2],
    pub logic_only: bool,
    pub update_load_order: bool,
    pub mod_id: Option<String>,
    pub mod_name: Option<String>,
}

/// Summary returned by [`run_cli`].
#[derive(Debug, Clone)]
pub struct OverlandCliSummary {
    pub mod_dir: PathBuf,
    pub report: OverlandReport,
    pub load_order_path: Option<PathBuf>,
}

/// Runs the `mojave-convert overland` CLI workflow: builds the optional
/// `SPEC-025` seamless overland mod layer (`mods/<game>-overland`) and
/// optionally appends it to `<world_out>/load_order.toml` without modifying
/// `mods/mojave`.
pub fn run_cli(opts: &OverlandCliOptions) -> Result<OverlandCliSummary, ConvertError> {
    use vault_formats::{Dat2Archive, Palette, Vfs};

    let resolved = crate::source::resolve(&opts.install, None)?;
    let short = crate::source::short_id(resolved.game);
    let mod_id = opts
        .mod_id
        .clone()
        .unwrap_or_else(|| format!("{short}-overland"));
    let mod_name = opts
        .mod_name
        .clone()
        .unwrap_or_else(|| match resolved.game {
            GameVariant::Fallout3 => "Capital Wasteland Seamless Overland".to_owned(),
            GameVariant::FalloutNewVegas => "Mojave Wasteland Seamless Overland".to_owned(),
        });

    let master_dat = opts.f2.join("master.dat");
    let archive = Dat2Archive::open(&master_dat)
        .map_err(|e| fail(format!("open {}: {e}", master_dat.display())))?;
    let pal_bytes = archive
        .read("color.pal")
        .map_err(|e| fail(format!("read color.pal: {e}")))?;
    let f2_maps_txt = archive
        .read("data/maps.txt")
        .map_err(|e| fail(format!("read data/maps.txt: {e}")))?;
    let palette = Palette::parse(&pal_bytes).map_err(|e| fail(format!("parse color.pal: {e}")))?;
    let palette_map = quantize::PaletteMap::new(&palette);

    let source = if opts.logic_only {
        None
    } else {
        Some(TextureSource::open(&resolved.data_dir)?)
    };

    let build_opts = OverlandOptions {
        grid: opts.grid,
        center_source: None,
        around_area: opts.around.clone(),
        logic_only: opts.logic_only,
        world_out: opts.world_out.clone(),
        mod_id: mod_id.clone(),
        mod_name,
        ..OverlandOptions::default()
    };

    let built = build_overland_layer(
        resolved.game,
        source.as_ref(),
        &pal_bytes,
        &palette_map,
        &f2_maps_txt,
        &build_opts,
    )?;

    built
        .layer
        .write(&opts.out)
        .map_err(|e| fail(format!("write {}: {e}", opts.out.display())))?;

    let load_order_path = if opts.update_load_order {
        let world_out = opts
            .world_out
            .as_deref()
            .ok_or_else(|| fail("--update-load-order requires --world-out <DIR>".to_owned()))?;
        let layer_rel = match opts.out.strip_prefix(world_out) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().replace('\\', "/"),
            _ => format!("mods/{mod_id}"),
        };
        Some(update_load_order(world_out, &layer_rel)?)
    } else {
        None
    };

    Ok(OverlandCliSummary {
        mod_dir: opts.out.clone(),
        report: built.report,
        load_order_path,
    })
}

#[cfg(test)]
mod tests {
    use super::add_to_load_order;

    #[test]
    fn a_layer_is_listed_switched_off_and_a_players_choice_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = add_to_load_order(dir.path(), "mods/more", true).unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        assert!(read().ends_with("layers = [\"mods/mojave\", \"mods/more\"]\n"));
        add_to_load_order(dir.path(), "mods/sounds", false).unwrap();
        let rows = |text: &str| -> Vec<(String, bool)> {
            let order: toml::Table = toml::from_str(text).unwrap();
            assert_eq!(order.len(), 1, "{text}");
            let rows = order["layer"].as_array().unwrap().iter();
            rows.map(|row| {
                let on = row.get("enabled").is_none_or(|e| e.as_bool().unwrap());
                (row["path"].as_str().unwrap().to_owned(), on)
            })
            .collect()
        };
        let listed = |on: bool| {
            [
                ("mods/mojave", true),
                ("mods/more", true),
                ("mods/sounds", on),
            ]
            .map(|(path, on)| (path.to_owned(), on))
        };
        assert_eq!(rows(&read()), listed(false));
        // Switched on in the launcher: another build leaves it so.
        std::fs::write(&path, read().replace("enabled = false", "enabled = true")).unwrap();
        add_to_load_order(dir.path(), "mods/sounds", false).unwrap();
        assert_eq!(rows(&read()), listed(true));
    }
}
