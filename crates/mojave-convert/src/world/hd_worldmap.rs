//! Optional HD Fallout 2 world-map tile layer (`art/intrface/wrldmp00..19.frm`).
//!
//! Decodes a source game's high-resolution Pip-Boy world map `.dds` texture
//! from its base texture BSAs, aligns it 1-to-1 with [`super::project::project`]'s
//! exact active rectangle (`[EDGE_MARGIN_PX .. world_px - EDGE_MARGIN_PX]`),
//! styles it for Fallout 2 `color.pal` readability, and slices it into opaque
//! `350 × 300` interface `.frm` tiles packaged as an additive optional
//! [`emit::ModLayer`] (`mods/<game>-hd-worldmap`).
//!
//! On Fallout 2's native `4 × 5` (`1400 × 1500`) tile grid, overriding
//! `art/intrface/wrldmp00.frm`..`wrldmp19.frm` aligns every existing
//! `data/city.txt` location circle directly onto its geographic landmark with
//! zero mutation of the base layer. Larger grids (`grid[0] * grid[1] > 20`)
//! register extra `art/intrface/hdwmNN.frm` rows starting at a caller-chosen
//! `intrface.lst` index.

use std::path::Path;

use emit::frm::{FrmDirection, FrmFrameSpec, FrmSpec, write_frm};
use quantize::{Dither, LAST_STATIC_INDEX, PaletteMap};

use crate::config::ConvertError;

use super::project::EDGE_MARGIN_PX;
use super::slides::{TextureSource, fit_rgba_aspect};

/// Standard width of one Fallout 2 world-map tile (`wrldmpNN.frm`).
pub const TILE_WIDTH: u16 = 350;
/// Standard height of one Fallout 2 world-map tile (`wrldmpNN.frm`).
pub const TILE_HEIGHT: u16 = 300;
/// Retail Fallout 2 `4 × 5` world-map tile grid (`1400 × 1500` px).
pub const DEFAULT_GRID: [u16; 2] = [4, 5];
/// Art category index for `art/intrface/` (`[[art]]`).
const INTRFACE_CATEGORY: u8 = 6;
/// Retail `intrface.lst` starting row for `WRLDMP00.FRM`..`WRLDMP19.FRM`.
pub const RETAIL_WORLDMAP_BASE_ROW: u32 = 339;
/// Default starting `intrface.lst` row when registering extra `hdwmNN.frm` tiles.
pub const DEFAULT_EXTRA_TILE_BASE_ROW: u32 = 520;

/// Deep charcoal-sepia backdrop painted in the outer world-map border margin.
const MARGIN_BG: [u8; 4] = [18, 16, 12, 255];
/// Subtle outer border line colour drawn around the active map rectangle.
const FRAME_OUTER: [u8; 4] = [138, 118, 78, 255];
/// Subtle inner border line colour drawn around the active map rectangle.
const FRAME_INNER: [u8; 4] = [66, 56, 38, 255];

/// Default fallback world-map DDS paths searched in `*Textures*.bsa` when no
/// explicit `WRLD.ICON` hint matches.
pub const FALLBACK_WORLDMAP_TEXTURES: [&str; 3] = [
    r"textures\interface\worldmap\wasteland_nv_2048_no_map.dds",
    r"textures\interface\worldmap\wasteland_2048_map.dds",
    r"textures\interface\worldmap\wasteland_2048_no_map.dds",
];

/// Visual styling applied to the source world-map texture before quantization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldMapStyle {
    /// Normalizes source luminance (2nd–99th percentile + mild gamma lift) and
    /// maps it onto a warm Fallout 2 sepia-parchment cartographic ramp so dark
    /// relief maps and bright grayscale Pip-Boy maps both keep crisp legibility
    /// beneath Fallout 2's green area circles and white labels.
    #[default]
    Parchment,
    /// Keeps the source texture's decoded RGB values unmodified.
    Raw,
}

/// Configuration for [`build_hd_worldmap_layer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HdWorldMapOptions {
    /// Tile grid `[columns, rows]`. Defaults to `[4, 5]` (`1400 × 1500` px).
    pub grid: [u16; 2],
    /// Margin kept clear around all four edges, matching
    /// [`EDGE_MARGIN_PX`] (`60`).
    pub margin_px: u16,
    /// Tone styling applied before `color.pal` quantization.
    pub style: WorldMapStyle,
    /// Optional aspect ratio `(width_span, height_span)` of the source `MNAM`
    /// rectangle; defaults to `[1, 1]` (square worldspaces).
    pub mnam_aspect: [u32; 2],
    /// Manifest `id` of the optional layer (`[a-z0-9_-]`, 1..=32 bytes).
    pub mod_id: String,
    /// Human-readable manifest `name` of the optional layer.
    pub mod_name: String,
    /// Version string written to `vault-mod.toml`.
    pub mod_version: String,
    /// First `intrface.lst` row used when `grid` exceeds `4 × 5` (`20` tiles).
    pub extra_tile_base_row: u32,
}

impl Default for HdWorldMapOptions {
    fn default() -> Self {
        Self {
            grid: DEFAULT_GRID,
            margin_px: EDGE_MARGIN_PX as u16,
            style: WorldMapStyle::Parchment,
            mnam_aspect: [1, 1],
            mod_id: "hd-worldmap".into(),
            mod_name: "HD World Map".into(),
            mod_version: "0.1.0".into(),
            extra_tile_base_row: DEFAULT_EXTRA_TILE_BASE_ROW,
        }
    }
}

/// Summary of a built optional HD world-map layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HdWorldMapReport {
    /// Full canvas pixel dimensions `[width, height]`.
    pub world_px: [u32; 2],
    /// Active map placement rectangle `[x, y, width, height]` inside `world_px`,
    /// matching [`super::project::project`].
    pub map_rect: [u32; 4],
    /// BSA or loose texture path decoded (if built from a [`TextureSource`]).
    pub source_texture: Option<String>,
    /// Number of `350 × 300` `.frm` tiles emitted.
    pub tiles: usize,
    /// First `intrface.lst` row of the tile sequence (`339` for `4 × 5`).
    pub first_art_row: u32,
    /// Whether the layer overrides retail `wrldmp00..19.frm` in place (`true`)
    /// or registers custom `hdwmNN.frm` rows (`false`).
    pub overrides_retail_tiles: bool,
}

fn fail(reason: impl Into<String>) -> ConvertError {
    ConvertError::stage("hd-worldmap", reason.into())
}

/// Resolves the highest-resolution world-map `.dds` texture available in
/// `source`, upgrading `_1024_` `WRLD.ICON` hints to `_2048_map` or `_2048_`
/// siblings when present.
pub fn find_worldmap_texture(
    source: &TextureSource,
    icon_hint: Option<&str>,
) -> Result<Option<(String, dds::Image)>, ConvertError> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(hint) = icon_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = hint.replace('/', "\\");
        let with_root = if normalized.to_ascii_lowercase().starts_with("textures\\") {
            normalized
        } else {
            format!("textures\\{normalized}")
        };
        let lower = with_root.to_ascii_lowercase();
        if lower.contains("_1024_") {
            candidates.push(lower.replace("_1024_", "_2048_"));
        }
        candidates.push(with_root);
    }
    for &fallback in &FALLBACK_WORLDMAP_TEXTURES {
        candidates.push(fallback.to_owned());
    }

    let mut seen = std::collections::BTreeSet::new();
    for path in candidates {
        let key = path.to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if let Some(img) = source.decode_dds(&path)? {
            return Ok(Some((path, img)));
        }
    }
    Ok(None)
}

/// Computes the exact active map placement rectangle `[x, y, w, h]` inside a
/// `world_px` canvas using the same uniform-scale centering math as
/// [`super::project::project`].
pub fn active_map_rect(
    grid: [u16; 2],
    margin_px: u16,
    mnam_aspect: [u32; 2],
) -> Result<([u32; 2], [u32; 4]), ConvertError> {
    if grid[0] == 0 || grid[1] == 0 {
        return Err(fail("world-map tile grid dimensions must be non-zero"));
    }
    let world_w = u32::from(grid[0]) * u32::from(TILE_WIDTH);
    let world_h = u32::from(grid[1]) * u32::from(TILE_HEIGHT);
    let margin = u32::from(margin_px);
    if margin * 2 >= world_w || margin * 2 >= world_h {
        return Err(fail(format!(
            "margin_px ({margin}) leaves no interior inside {world_w}×{world_h}"
        )));
    }
    let inner_w = (world_w - 2 * margin) as f64;
    let inner_h = (world_h - 2 * margin) as f64;
    let span_w = f64::from(mnam_aspect[0].max(1));
    let span_h = f64::from(mnam_aspect[1].max(1));
    let scale = (inner_w / span_w).min(inner_h / span_h);
    let map_w = (span_w * scale).round().clamp(1.0, inner_w) as u32;
    let map_h = (span_h * scale).round().clamp(1.0, inner_h) as u32;
    let pad_x = ((inner_w - f64::from(map_w)) * 0.5).round() as u32;
    let pad_y = ((inner_h - f64::from(map_h)) * 0.5).round() as u32;
    Ok((
        [world_w, world_h],
        [margin + pad_x, margin + pad_y, map_w, map_h],
    ))
}

/// A composited RGBA8 world-map canvas ready for slicing into `350 × 300` tiles.
#[derive(Debug, Clone)]
pub struct ComposedWorldMap {
    pub rgba: Vec<u8>,
    pub world_px: [u32; 2],
    pub map_rect: [u32; 4],
}

/// Composites `src_rgba` (`src_w × src_h`) into the full world-map canvas,
/// aligning it with [`active_map_rect`], styling according to `options.style`,
/// and drawing a clean inset cartographic frame inside the margin.
pub fn compose_worldmap_rgba(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    options: &HdWorldMapOptions,
) -> Result<ComposedWorldMap, ConvertError> {
    let (world_px, rect) = active_map_rect(options.grid, options.margin_px, options.mnam_aspect)?;
    let [world_w, world_h] = world_px;
    let [rx, ry, rw, rh] = rect;
    let styled = match options.style {
        WorldMapStyle::Parchment => apply_parchment_style(src_rgba),
        WorldMapStyle::Raw => ensure_opaque(src_rgba),
    };
    let fitted = fit_rgba_aspect(
        &styled,
        src_w,
        src_h,
        u16::try_from(rw).map_err(|_| fail("world-map width exceeds u16"))?,
        u16::try_from(rh).map_err(|_| fail("world-map height exceeds u16"))?,
        MARGIN_BG,
    )?;

    let mut canvas = vec![0u8; (world_w as usize) * (world_h as usize) * 4];
    for px in canvas.as_chunks_mut::<4>().0 {
        *px = MARGIN_BG;
    }

    // Blit fitted active map into [rx..rx+rw] × [ry..ry+rh].
    for y in 0..rh as usize {
        let src_row = y * (rw as usize) * 4;
        let dst_row = (((ry as usize) + y) * (world_w as usize) + (rx as usize)) * 4;
        canvas[dst_row..dst_row + (rw as usize) * 4]
            .copy_from_slice(&fitted[src_row..src_row + (rw as usize) * 4]);
    }

    // Subtle double border just outside the active map rectangle.
    draw_rect_outline(
        &mut canvas,
        world_w,
        world_h,
        rx.saturating_sub(2),
        ry.saturating_sub(2),
        (rw + 4).min(world_w.saturating_sub(rx.saturating_sub(2))),
        (rh + 4).min(world_h.saturating_sub(ry.saturating_sub(2))),
        FRAME_INNER,
    );
    draw_rect_outline(
        &mut canvas,
        world_w,
        world_h,
        rx.saturating_sub(5),
        ry.saturating_sub(5),
        (rw + 10).min(world_w.saturating_sub(rx.saturating_sub(5))),
        (rh + 10).min(world_h.saturating_sub(ry.saturating_sub(5))),
        FRAME_OUTER,
    );

    Ok(ComposedWorldMap {
        rgba: canvas,
        world_px,
        map_rect: rect,
    })
}

/// Builds an optional HD world-map [`emit::ModLayer`] from a decoded RGBA image
/// and Fallout 2 `color.pal` [`PaletteMap`].
///
/// Returns `(layer, quantized_preview_rgba, report)` where
/// `quantized_preview_rgba` is the exact stitched post-quantization RGBA8 image
/// (`world_px[0] × world_px[1]`) suitable for gallery PNG inspection.
pub fn build_hd_worldmap_layer_from_rgba(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    palette: &vault_formats::Palette,
    palette_map: &PaletteMap,
    options: &HdWorldMapOptions,
    source_texture: Option<String>,
) -> Result<(emit::ModLayer, Vec<u8>, HdWorldMapReport), ConvertError> {
    let ComposedWorldMap {
        rgba: canvas,
        world_px,
        map_rect,
    } = compose_worldmap_rgba(src_rgba, src_w, src_h, options)?;
    let static_map = palette_map
        .capped(LAST_STATIC_INDEX)
        .map_err(|e| fail(format!("cap palette map: {e}")))?;
    let mut layer = emit::ModLayer::new(&options.mod_id, &options.mod_name, &options.mod_version)
        .map_err(|e| fail(format!("init layer: {e}")))?;

    let cols = usize::from(options.grid[0]);
    let rows = usize::from(options.grid[1]);
    let tile_count = cols * rows;
    let overrides_retail_tiles = options.grid == DEFAULT_GRID;
    let first_art_row = if overrides_retail_tiles {
        RETAIL_WORLDMAP_BASE_ROW
    } else {
        options.extra_tile_base_row
    };

    let tw = usize::from(TILE_WIDTH);
    let th = usize::from(TILE_HEIGHT);
    let world_w = world_px[0] as usize;
    let world_h = world_px[1] as usize;
    let mut preview_rgba = vec![0u8; world_w * world_h * 4];
    let mut tile_rgba = vec![0u8; tw * th * 4];

    for row in 0..rows {
        for col in 0..cols {
            let tile_idx = row * cols + col;
            let ox = col * tw;
            let oy = row * th;
            for y in 0..th {
                let src_off = ((oy + y) * world_w + ox) * 4;
                let dst_off = y * tw * 4;
                tile_rgba[dst_off..dst_off + tw * 4]
                    .copy_from_slice(&canvas[src_off..src_off + tw * 4]);
            }
            let indexed = quantize::quantize(
                &tile_rgba,
                u32::from(TILE_WIDTH),
                u32::from(TILE_HEIGHT),
                &static_map,
                Dither::ordered(),
            )
            .map_err(|e| fail(format!("quantize tile {tile_idx}: {e}")))?;

            // Stitch quantized pixels into the preview image for visual QA.
            let decoded_tile = quantize::to_rgba(&indexed, palette);
            for y in 0..th {
                let src_off = y * tw * 4;
                let dst_off = ((oy + y) * world_w + ox) * 4;
                preview_rgba[dst_off..dst_off + tw * 4]
                    .copy_from_slice(&decoded_tile[src_off..src_off + tw * 4]);
            }

            let frm_bytes = write_frm(&FrmSpec {
                fps: 1,
                action_frame: 0,
                directions: vec![FrmDirection {
                    shift: [0, 0],
                    frames: vec![FrmFrameSpec {
                        width: TILE_WIDTH,
                        height: TILE_HEIGHT,
                        displacement: [0, 0],
                        pixels: indexed,
                    }],
                }],
            })
            .map_err(|e| fail(format!("write tile {tile_idx} FRM: {e}")))?;

            let file_name = if overrides_retail_tiles {
                format!("wrldmp{tile_idx:02}.frm")
            } else {
                format!("hdwm{tile_idx:02}.frm")
            };
            let rel_path = format!("art/intrface/{file_name}");
            layer
                .insert(&rel_path, frm_bytes)
                .map_err(|e| fail(format!("insert {rel_path}: {e}")))?;
            if !overrides_retail_tiles {
                layer
                    .register_art(
                        INTRFACE_CATEGORY,
                        &file_name,
                        first_art_row + tile_idx as u32,
                    )
                    .map_err(|e| fail(format!("register {file_name}: {e}")))?;
            }
        }
    }

    let report = HdWorldMapReport {
        world_px,
        map_rect,
        source_texture,
        tiles: tile_count,
        first_art_row,
        overrides_retail_tiles,
    };
    Ok((layer, preview_rgba, report))
}

/// Optional regional encounter generation inputs bundled alongside the HD
/// world-map tiles inside the same additive [`emit::ModLayer`].
pub struct OptionalEncountersInput<'a> {
    pub loaded: &'a crate::audit_story::load::Loaded,
    pub main_worldspace: &'a str,
    pub placements: &'a crate::placements::PlacementIndex,
    pub maps_txt: &'a [u8],
    pub palette_bytes: &'a [u8],
    pub grid_options: super::encounters::EncounterGridOptions,
    pub allow_family_fallback: bool,
    /// When `true` (default), generates self-contained Target B backdrop
    /// encounter arenas (`mfencdes`, `mfencmnt`, `mfenccty`) painted from
    /// source landscape textures so encounters render cleanly above both
    /// `--logic-only` and `--standalone` rendered `mods/mojave` layers.
    pub build_biome_arenas: bool,
}

/// Output of [`build_complete_hd_worldmap_mod`] /
/// [`build_complete_hd_worldmap_mod_from_rgba`].
#[derive(Debug)]
pub struct CompleteHdWorldMap {
    pub layer: emit::ModLayer,
    pub preview_rgba: Vec<u8>,
    pub report: HdWorldMapReport,
    pub encounter_stats: Option<super::encounters::EncounterStats>,
    pub bound_actor_pids: usize,
    pub arena_count: usize,
}

/// Builds a complete optional HD world-map [`emit::ModLayer`] from a decoded
/// RGBA image, optionally bundling self-contained Target B biome encounter
/// arenas (`mfenc_{des,mnt,cty}`) and a `vault_formats`-validated regional
/// `data/worldmap.txt` driven by [`OptionalEncountersInput`].
#[allow(clippy::too_many_arguments)]
pub fn build_complete_hd_worldmap_mod_from_rgba(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    palette: &vault_formats::Palette,
    palette_map: &PaletteMap,
    options: &HdWorldMapOptions,
    source_texture: Option<String>,
    texture_source: Option<&TextureSource>,
    encounters: Option<&OptionalEncountersInput<'_>>,
) -> Result<CompleteHdWorldMap, ConvertError> {
    let (mut layer, preview_rgba, report) = build_hd_worldmap_layer_from_rgba(
        src_rgba,
        src_w,
        src_h,
        palette,
        palette_map,
        options,
        source_texture,
    )?;
    let (encounter_stats, bound_actor_pids, arena_count) = if let Some(enc) = encounters {
        let mut grid_opts = enc.grid_options.clone();
        grid_opts.tile_grid = options.grid;
        grid_opts.margin_px = i32::from(options.margin_px);
        let plan = super::encounters::sample_world_encounters(
            enc.loaded,
            enc.main_worldspace,
            &grid_opts,
        )?;
        let actor_pids = super::encounters::actor_pids_from_placements(
            enc.placements,
            enc.loaded,
            &plan,
            enc.allow_family_fallback,
        );
        let (effective_maps_txt, terrain_maps, arenas) = if enc.build_biome_arenas {
            let built = super::encounters::build_biome_arenas_into_layer(
                &mut layer,
                texture_source,
                enc.palette_bytes,
                palette_map,
                enc.maps_txt,
            )?;
            (built.maps_txt, built.terrain_maps, built.arenas.len())
        } else {
            let tmaps = super::encounters::terrain_maps_from_maps_txt(enc.maps_txt)?;
            (enc.maps_txt.to_vec(), tmaps, 0)
        };
        let wm_bytes = super::encounters::write_worldmap_txt(
            &plan,
            &actor_pids,
            &terrain_maps,
            &effective_maps_txt,
            report.first_art_row,
        )?;
        layer
            .insert(emit::worldmap::WORLDMAP_PATH, wm_bytes)
            .map_err(|e| fail(format!("insert worldmap.txt: {e}")))?;
        (Some(plan.stats), actor_pids.len(), arenas)
    } else {
        (None, 0, 0)
    };
    Ok(CompleteHdWorldMap {
        layer,
        preview_rgba,
        report,
        encounter_stats,
        bound_actor_pids,
        arena_count,
    })
}

/// Discovers the source game's high-resolution world-map texture under
/// `data_dir` and builds a complete optional HD world-map [`emit::ModLayer`],
/// optionally bundling regional encounters and Target B biome encounter arenas.
pub fn build_complete_hd_worldmap_mod(
    data_dir: &Path,
    icon_hint: Option<&str>,
    palette: &vault_formats::Palette,
    palette_map: &PaletteMap,
    options: &HdWorldMapOptions,
    encounters: Option<&OptionalEncountersInput<'_>>,
) -> Result<CompleteHdWorldMap, ConvertError> {
    let source = TextureSource::open(data_dir)?;
    let (path, img) = find_worldmap_texture(&source, icon_hint)?.ok_or_else(|| {
        fail(format!(
            "no world-map .dds texture found in {}",
            data_dir.display()
        ))
    })?;
    build_complete_hd_worldmap_mod_from_rgba(
        &img.rgba,
        img.width,
        img.height,
        palette,
        palette_map,
        options,
        Some(path),
        Some(&source),
        encounters,
    )
}

/// CLI options for `mojave-convert hd-worldmap`.
#[derive(Debug, Clone)]
pub struct HdWorldmapCliOptions {
    pub install: crate::source::Install,
    pub f2: std::path::PathBuf,
    pub out: std::path::PathBuf,
    pub world_out: Option<std::path::PathBuf>,
    pub style: WorldMapStyle,
    pub no_encounters: bool,
    pub stock_encounter_maps: bool,
    pub jobs: usize,
}

/// Summary returned by [`run_cli`].
#[derive(Debug, Clone)]
pub struct HdWorldmapCliSummary {
    pub mod_dir: std::path::PathBuf,
    pub preview_png: std::path::PathBuf,
    pub report: HdWorldMapReport,
    pub encounter_stats: Option<super::encounters::EncounterStats>,
    pub bound_actor_pids: usize,
    pub arena_count: usize,
}

/// Runs the `mojave-convert hd-worldmap` CLI workflow: builds the optional
/// `mods/<game>-hd-worldmap/` layer plus a `gallery/<game>-hd-worldmap.png`
/// quantized preview without touching the base `mods/mojave` layer.
pub fn run_cli(opts: &HdWorldmapCliOptions) -> Result<HdWorldmapCliSummary, ConvertError> {
    use vault_formats::{Dat2Archive, Palette, Vfs};

    let resolved = crate::source::resolve(&opts.install, None)?;
    let (short, display, main_worldspace, icon_hint) = match resolved.game {
        mir::GameVariant::Fallout3 => (
            "fo3",
            "Capital Wasteland HD World Map",
            "Wasteland",
            r"Interface\Worldmap\Wasteland_1024_no_map.dds",
        ),
        mir::GameVariant::FalloutNewVegas => (
            "fnv",
            "Mojave Wasteland HD World Map",
            "WastelandNV",
            r"interface\worldmap\wasteland_nv_1024_no_map.dds",
        ),
    };

    let master_dat = opts.f2.join("master.dat");
    let archive = Dat2Archive::open(&master_dat)
        .map_err(|e| fail(format!("open {}: {e}", master_dat.display())))?;
    let pal_bytes = archive
        .read("color.pal")
        .map_err(|e| fail(format!("read color.pal: {e}")))?;
    let palette = Palette::parse(&pal_bytes).map_err(|e| fail(format!("parse color.pal: {e}")))?;
    let palette_map = PaletteMap::new(&palette);

    let mod_id = format!("{short}-hd-worldmap");
    let wm_opts = HdWorldMapOptions {
        style: opts.style,
        mod_id: mod_id.clone(),
        mod_name: display.to_owned(),
        ..HdWorldMapOptions::default()
    };

    let built = if let Some(world_out) = opts.world_out.as_deref().filter(|_| !opts.no_encounters) {
        // The world build's load order (its layer's plugin list): with
        // several masters, every one read and merged as the planner does;
        // otherwise the game's master alone.
        let world_plugins = super::masters::layer_plugins(world_out).filter(|p| p.len() > 1);
        let loaded = if let Some(plugins) = world_plugins {
            super::masters::load_merged(&resolved.data_dir, &plugins, opts.jobs)
                .map_err(|e| fail(format!("load {}: {e}", plugins.join(", "))))?
                .0
        } else {
            let master_name = resolved.game.master_name();
            let esm_path = find_file_ci(&resolved.data_dir, master_name).ok_or_else(|| {
                fail(format!(
                    "no {master_name} in {}",
                    resolved.data_dir.display()
                ))
            })?;
            let esm_bytes = std::fs::read(&esm_path)
                .map_err(|e| fail(format!("read {}: {e}", esm_path.display())))?;
            crate::audit_story::load::load(&esm_bytes, master_name, opts.jobs)
                .map_err(|e| fail(format!("load {master_name}: {e}")))?
        };
        let placements_path = world_out.join(crate::placements::FILE_NAME);
        let placements_text = std::fs::read_to_string(&placements_path)
            .map_err(|e| fail(format!("read {}: {e}", placements_path.display())))?;
        let placements: crate::placements::PlacementIndex = serde_json::from_str(&placements_text)
            .map_err(|e| fail(format!("parse {}: {e}", placements_path.display())))?;
        let maps_txt_path = world_out.join("mods/mojave/data/maps.txt");
        let maps_txt = std::fs::read(&maps_txt_path)
            .map_err(|e| fail(format!("read {}: {e}", maps_txt_path.display())))?;
        let enc = OptionalEncountersInput {
            loaded: &loaded,
            main_worldspace,
            placements: &placements,
            maps_txt: &maps_txt,
            palette_bytes: &pal_bytes,
            grid_options: super::encounters::EncounterGridOptions::default(),
            allow_family_fallback: true,
            build_biome_arenas: !opts.stock_encounter_maps,
        };
        build_complete_hd_worldmap_mod(
            &resolved.data_dir,
            Some(icon_hint),
            &palette,
            &palette_map,
            &wm_opts,
            Some(&enc),
        )?
    } else {
        build_complete_hd_worldmap_mod(
            &resolved.data_dir,
            Some(icon_hint),
            &palette,
            &palette_map,
            &wm_opts,
            None,
        )?
    };

    let mod_dir = opts.out.join("mods").join(&mod_id);
    if let Some(parent) = mod_dir.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(format!("create {}: {e}", parent.display())))?;
    }
    built
        .layer
        .write(&mod_dir)
        .map_err(|e| fail(format!("write {}: {e}", mod_dir.display())))?;

    let gallery_dir = opts.out.join("gallery");
    std::fs::create_dir_all(&gallery_dir)
        .map_err(|e| fail(format!("create {}: {e}", gallery_dir.display())))?;
    let preview_png = gallery_dir.join(format!("{mod_id}.png"));
    let png_bytes = foundry_gallery::encode_png(
        &built.preview_rgba,
        built.report.world_px[0],
        built.report.world_px[1],
    )
    .map_err(|e| fail(format!("encode preview PNG: {e}")))?;
    std::fs::write(&preview_png, png_bytes)
        .map_err(|e| fail(format!("write {}: {e}", preview_png.display())))?;

    Ok(HdWorldmapCliSummary {
        mod_dir,
        preview_png,
        report: built.report,
        encounter_stats: built.encounter_stats,
        bound_actor_pids: built.bound_actor_pids,
        arena_count: built.arena_count,
    })
}

fn find_file_ci(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let mut matches: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// Discovers the source game's high-resolution world-map texture under
/// `data_dir` and builds an optional HD world-map [`emit::ModLayer`].
pub fn build_hd_worldmap_layer(
    data_dir: &Path,
    icon_hint: Option<&str>,
    palette: &vault_formats::Palette,
    palette_map: &PaletteMap,
    options: &HdWorldMapOptions,
) -> Result<(emit::ModLayer, Vec<u8>, HdWorldMapReport), ConvertError> {
    let source = TextureSource::open(data_dir)?;
    let (path, img) = find_worldmap_texture(&source, icon_hint)?.ok_or_else(|| {
        fail(format!(
            "no world-map .dds texture found in {}",
            data_dir.display()
        ))
    })?;
    build_hd_worldmap_layer_from_rgba(
        &img.rgba,
        img.width,
        img.height,
        palette,
        palette_map,
        options,
        Some(path),
    )
}

fn ensure_opaque(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    out
}

/// Normalizes luminance using 2nd–99th percentiles and maps onto a 3-stop
/// Fallout 2 sepia-parchment cartographic ramp so dark relief maps and bright
/// grayscale maps share consistent contrast under Fallout 2's green circles.
fn apply_parchment_style(rgba: &[u8]) -> Vec<u8> {
    let mut hist = [0u64; 256];
    let mut total = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        let lum = ((77 * u32::from(px[0]) + 150 * u32::from(px[1]) + 29 * u32::from(px[2])) >> 8)
            .min(255) as usize;
        hist[lum] += 1;
        total += 1;
    }
    let (lo, hi) = if total == 0 {
        (0.0f32, 255.0f32)
    } else {
        let lo_target = (total * 2) / 100;
        let hi_target = (total * 99) / 100;
        let mut acc = 0u64;
        let mut lo_v = 0u8;
        let mut hi_v = 255u8;
        let mut got_lo = false;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if !got_lo && acc >= lo_target {
                lo_v = i as u8;
                got_lo = true;
            }
            if acc >= hi_target {
                hi_v = i as u8;
                break;
            }
        }
        if hi_v <= lo_v.saturating_add(16) {
            (0.0, 255.0)
        } else {
            (f32::from(lo_v), f32::from(hi_v))
        }
    };
    let inv = 1.0 / (hi - lo).max(1.0);

    // 3-stop sepia-olive parchment ramp: ink -> mid wasteland -> bright road/contour.
    const C0: [f32; 3] = [20.0, 18.0, 13.0];
    const C1: [f32; 3] = [116.0, 100.0, 68.0];
    const C2: [f32; 3] = [224.0, 200.0, 144.0];

    let mut out = vec![0u8; rgba.len()];
    for (src, dst) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0)
    {
        let lum =
            (0.299 * f32::from(src[0]) + 0.587 * f32::from(src[1]) + 0.114 * f32::from(src[2]))
                .clamp(0.0, 255.0);
        let t = ((lum - lo) * inv).clamp(0.0, 1.0).powf(0.84);
        let (a, b, u) = if t < 0.55 {
            (C0, C1, t / 0.55)
        } else {
            (C1, C2, (t - 0.55) / 0.45)
        };
        dst[0] = (a[0] + (b[0] - a[0]) * u).round().clamp(0.0, 255.0) as u8;
        dst[1] = (a[1] + (b[1] - a[1]) * u).round().clamp(0.0, 255.0) as u8;
        dst[2] = (a[2] + (b[2] - a[2]) * u).round().clamp(0.0, 255.0) as u8;
        dst[3] = 255;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_rect_outline(
    canvas: &mut [u8],
    cw: u32,
    ch: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: [u8; 4],
) {
    if w == 0 || h == 0 || x >= cw || y >= ch {
        return;
    }
    let x1 = (x + w - 1).min(cw - 1);
    let y1 = (y + h - 1).min(ch - 1);
    let mut put = |px: u32, py: u32| {
        let off = ((py as usize) * (cw as usize) + (px as usize)) * 4;
        canvas[off..off + 4].copy_from_slice(&color);
    };
    for px in x..=x1 {
        put(px, y);
        put(px, y1);
    }
    for py in y..=y1 {
        put(x, py);
        put(x1, py);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::Palette;
    use vault_formats::frm::FrmArchive;

    fn synthetic_topo(w: u32, h: u32) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let ridge = (((x * 13 + y * 7) % 180) + 30) as u8;
                let road = if x == w / 2 || y == h / 2 { 245 } else { ridge };
                rgba.extend_from_slice(&[road, road, road, 255]);
            }
        }
        rgba
    }

    #[test]
    fn slicing_4x5_matches_project_bounds_and_emits_20_opaque_350x300_frms() {
        let (world_px, rect) =
            active_map_rect(DEFAULT_GRID, EDGE_MARGIN_PX as u16, [1, 1]).unwrap();
        assert_eq!(world_px, [1400, 1500]);
        assert_eq!(rect, [60, 110, 1280, 1280]);

        let pal_bytes = quantize::fixture::synthetic_palette();
        let palette = Palette::parse(&pal_bytes).unwrap();
        let map = PaletteMap::new(&palette);
        let src = synthetic_topo(256, 256);
        let opts = HdWorldMapOptions {
            mod_id: "test-hd-wm".into(),
            mod_name: "Test HD World Map".into(),
            ..HdWorldMapOptions::default()
        };
        let (layer, preview, report) =
            build_hd_worldmap_layer_from_rgba(&src, 256, 256, &palette, &map, &opts, None).unwrap();

        assert_eq!(report.world_px, [1400, 1500]);
        assert_eq!(report.map_rect, [60, 110, 1280, 1280]);
        assert_eq!(report.tiles, 20);
        assert_eq!(report.first_art_row, RETAIL_WORLDMAP_BASE_ROW);
        assert!(report.overrides_retail_tiles);
        assert_eq!(preview.len(), 1400 * 1500 * 4);
        assert_eq!(layer.files().len(), 20);

        for i in 0..20 {
            let bytes = layer
                .files()
                .get(&format!("art/intrface/wrldmp{i:02}.frm"))
                .expect("wrldmp tile present");
            let frm = FrmArchive::parse(bytes).expect("tile FRM parses");
            let frame = frm.frame(0, 0).expect("frame 0 present");
            assert_eq!((frame.width, frame.height), (TILE_WIDTH, TILE_HEIGHT));
            assert!(
                frame
                    .pixels()
                    .iter()
                    .all(|&p| (1..=LAST_STATIC_INDEX).contains(&p)),
                "tile {i} must stay strictly within opaque static indices 1..={LAST_STATIC_INDEX}"
            );
        }

        // Verify ModLayer::write validates and persists cleanly.
        let out_dir =
            std::env::temp_dir().join(format!("mojave-hd-wm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);
        layer.write(&out_dir).expect("layer writes cleanly");
        assert!(out_dir.join("vault-mod.toml").is_file());
        assert!(out_dir.join("art/intrface/wrldmp00.frm").is_file());
        assert!(out_dir.join("art/intrface/wrldmp19.frm").is_file());
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    #[ignore = "real-install HD worldmap builder: set MOJAVE_FO2_DIR, MOJAVE_FO3_DATA, MOJAVE_FNV_DATA, MOJAVE_HD_WORLDMAP_OUT"]
    fn real_install_fo3_and_fnv_hd_worldmap_layers() {
        use vault_formats::Vfs;

        let f2_dir =
            std::path::PathBuf::from(std::env::var("MOJAVE_FO2_DIR").expect("MOJAVE_FO2_DIR"));
        let out_dir = std::path::PathBuf::from(
            std::env::var("MOJAVE_HD_WORLDMAP_OUT").expect("MOJAVE_HD_WORLDMAP_OUT"),
        );
        std::fs::create_dir_all(&out_dir).unwrap();

        let master = vault_formats::Dat2Archive::open(f2_dir.join("master.dat")).unwrap();
        let pal_bytes = master.read("color.pal").unwrap();
        let palette = Palette::parse(&pal_bytes).unwrap();
        let palette_map = PaletteMap::new(&palette);

        let jobs = [
            (
                "MOJAVE_FO3_DATA",
                "fo3-hd-worldmap",
                "Capital Wasteland HD World Map",
                r"Interface\Worldmap\Wasteland_1024_no_map.dds",
            ),
            (
                "MOJAVE_FNV_DATA",
                "fnv-hd-worldmap",
                "Mojave Wasteland HD World Map",
                r"interface\worldmap\wasteland_nv_1024_no_map.dds",
            ),
        ];

        let mut ran = 0usize;
        for (env_key, id, name, hint) in jobs {
            let Ok(data_dir) = std::env::var(env_key) else {
                continue;
            };
            ran += 1;
            let t0 = std::time::Instant::now();
            let opts = HdWorldMapOptions {
                mod_id: id.into(),
                mod_name: name.into(),
                ..HdWorldMapOptions::default()
            };
            let (layer, preview, report) = build_hd_worldmap_layer(
                Path::new(&data_dir),
                Some(hint),
                &palette,
                &palette_map,
                &opts,
            )
            .unwrap();
            let mod_dir = out_dir.join("mods").join(id);
            layer.write(&mod_dir).unwrap();
            let png = foundry_gallery::encode_png(&preview, report.world_px[0], report.world_px[1])
                .unwrap();
            std::fs::write(out_dir.join(format!("{id}-1400x1500.png")), png).unwrap();
            eprintln!(
                "{id}: source={:?} tiles={} rect={:?} written to {} in {:.2}s",
                report.source_texture,
                report.tiles,
                report.map_rect,
                mod_dir.display(),
                t0.elapsed().as_secs_f64()
            );
        }
        assert!(ran > 0, "set MOJAVE_FO3_DATA and/or MOJAVE_FNV_DATA");
    }
}
