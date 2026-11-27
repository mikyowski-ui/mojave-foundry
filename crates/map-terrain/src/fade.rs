//! Real floor tiles under a painted backdrop's fade pixels
//! ([`build_fade_floor`]).
//!
//! The engine dissolves a faded pixel by blending it with what the canvas
//! holds underneath: the floor tiles and the backdrop's depth-0 paint. A
//! painted wall replaced the floor there, and the floor squares of a
//! painted map are blank, so the blend finds black. This module cuts the
//! floor that lies under the walls (the ground image with the statics'
//! floor-only plane over it, `map_slicer::BackdropStatics::under_floor`)
//! into floor tiles for the squares that need them, so the builder can
//! write them under the backdrop:
//!
//! 1. **Squares.** Every square holding at least one fade pixel (by the
//!    engine's `pick_square` at the pixel), plus every square within
//!    [`FadeFloorOptions::margin_squares`] of one along both square axes.
//! 2. **Tiles.** Each covered square's tile is cut exactly as
//!    [`crate::build_ground`] cuts them: the 80 × 36 box at
//!    `square_corner(q, false)`, a box pixel belonging to `q` exactly when
//!    `pick_square` returns `q`, index 0 elsewhere. A pixel takes the
//!    topmost layer that paints it (layers bottom first); with `visible`
//!    given, a pixel the composed backdrop leaves 0 stays 0 (a district's
//!    cleared margin is not drawn back from under it). The images are
//!    already dithered at absolute coordinates, so a tile matches the
//!    backdrop pixel for pixel.
//! 3. **Library.** Every other square is blank (its tile all index 0,
//!    flagged in [`crate::Ground::blank_squares`]; a covered square with
//!    nothing under it is blank too). Then the library code of
//!    [`crate::build_ground`]: exact duplicates first, the blank tile a
//!    class of its own, and only past [`FadeFloorOptions::library_cap`]
//!    distinct drawn tiles a merge ([`FadeFloorOptions::library_method`],
//!    the greedy merge by default) with the seam-aware choice per square;
//!    [`FadeFloorReport`] says whether it merged and with what error.

use std::collections::BTreeSet;
use std::time::Duration;

use quantize::PaletteMap;
use vault_formats::geometry::HexGrid;

use crate::{
    Ground, GroundStats, LibraryMethod, SQUARES, TILE_HEIGHT, TILE_PIXELS, TILE_WIDTH,
    TerrainError, library, settle_blank_tile, square_shape,
};

/// An indexed plane of map screen space: pixel `(0, 0)` at `origin`,
/// row-major, `width * height` entries; 0 is nothing painted (for a fade
/// plane: not faded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexedPlane<'a> {
    pub origin: [i32; 2],
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

impl IndexedPlane<'_> {
    fn check(&self, key: &'static str) -> Result<(), TerrainError> {
        let expected = u64::from(self.width) * u64::from(self.height);
        if self.pixels.len() as u64 != expected {
            return Err(TerrainError::InvalidOption {
                key,
                reason: format!(
                    "a {} x {} plane needs {expected} pixels, it holds {}",
                    self.width,
                    self.height,
                    self.pixels.len()
                ),
            });
        }
        Ok(())
    }

    fn at(&self, x: i64, y: i64) -> u8 {
        let (i, j) = (x - i64::from(self.origin[0]), y - i64::from(self.origin[1]));
        if i < 0 || j < 0 || i >= i64::from(self.width) || j >= i64::from(self.height) {
            return 0;
        }
        self.pixels[(j * i64::from(self.width) + i) as usize]
    }
}

/// Tunables of [`build_fade_floor`].
#[derive(Debug, Clone, PartialEq)]
pub struct FadeFloorOptions {
    /// Squares around each square with a fade pixel that get a tile too,
    /// along both square axes (default 1).
    pub margin_squares: u32,
    /// Most drawn tiles in the library, the blank tile not counted
    /// (default 1,024, well inside the 4,094 a layer may add); at least 1.
    pub library_cap: usize,
    /// How the library meets the cap (default
    /// [`LibraryMethod::GreedyMerge`]).
    pub library_method: LibraryMethod,
    /// As [`crate::TerrainOptions::cluster_iterations`] (default 8).
    pub cluster_iterations: u32,
    /// As [`crate::TerrainOptions::seam_weight`] (default 1).
    pub seam_weight: f32,
    /// Worker threads; 0 is treated as 1. Never changes output.
    pub jobs: usize,
}

impl Default for FadeFloorOptions {
    fn default() -> Self {
        FadeFloorOptions {
            margin_squares: 1,
            library_cap: 1024,
            library_method: LibraryMethod::GreedyMerge,
            cluster_iterations: 8,
            seam_weight: 1.0,
            jobs: 1,
        }
    }
}

/// What [`build_fade_floor`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FadeFloorReport {
    /// Fade pixels read (on the map's squares).
    pub fade_pixels: u64,
    /// Squares holding at least one fade pixel.
    pub fade_squares: usize,
    /// Squares given a drawn tile (fade squares and their margin, less
    /// those with nothing under them).
    pub covered_squares: usize,
    /// Distinct drawn tiles before any merge.
    pub distinct_tiles: usize,
    /// Drawn tiles in the library (the blank tile not counted).
    pub tiles_used: usize,
    /// Whether the cap made a merge necessary.
    pub merged: bool,
    /// Covered squares whose tile is not their own.
    pub substituted_squares: usize,
    /// Mean over the covered squares of the per-pixel Oklab error of the
    /// tile each uses against its own; 0 without a merge.
    pub mean_error: f64,
    /// The largest such error.
    pub worst_error: f64,
}

impl FadeFloorReport {
    /// One line for `map-report.md`.
    pub fn to_line(&self) -> String {
        let merge = if self.merged {
            format!(
                "merged from {} distinct: {} squares substituted, mean error {:.4}, worst {:.4}",
                self.distinct_tiles, self.substituted_squares, self.mean_error, self.worst_error
            )
        } else {
            "no merge".to_owned()
        };
        format!(
            "fade floor: {} fade pixels on {} squares, {} squares covered, {} tiles ({merge})",
            self.fade_pixels, self.fade_squares, self.covered_squares, self.tiles_used
        )
    }
}

/// The floor tiles under one elevation's fade pixels (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct FadeFloor {
    /// The library, the 10,000 squares and [`Ground::blank_squares`] (10,000
    /// entries: every square without a drawn tile), as a ground carries
    /// them; its statistics are the library's (no land was read).
    pub ground: Ground,
    pub report: FadeFloorReport,
}

impl FadeFloor {
    /// The library without the blank tile and the squares with every blank
    /// square set to `blank` (a map writer's blank-tile value, such as
    /// `map_builder::BLANK_SQUARE`): the shape a writer that never ships an
    /// all-zero tile takes.
    pub fn library_with_blank(&self, blank: u16) -> (Vec<Vec<u8>>, Vec<u16>) {
        let zero = self
            .ground
            .tiles
            .iter()
            .position(|t| t.iter().all(|&i| i == 0));
        let tiles: Vec<Vec<u8>> = self
            .ground
            .tiles
            .iter()
            .enumerate()
            .filter(|(k, _)| Some(*k) != zero)
            .map(|(_, t)| t.clone())
            .collect();
        let squares = self
            .ground
            .squares
            .iter()
            .enumerate()
            .map(|(q, &entry)| {
                let entry = usize::from(entry);
                if self.ground.is_blank(q) || Some(entry) == zero {
                    blank
                } else {
                    match zero {
                        Some(z) if entry > z => (entry - 1) as u16,
                        _ => entry as u16,
                    }
                }
            })
            .collect();
        (tiles, squares)
    }
}

/// Floor tiles for the squares under `fade`'s pixels (module notes).
/// `layers` are the floor under the backdrop, bottom first (the ground
/// image, then the statics' floor-only plane); `fade` is the composed
/// backdrop's fade plane (non-zero: faded); `visible`, when given, the
/// composed backdrop's colour plane. Refused: a plane whose pixel count
/// does not match its size, a library cap of 0.
pub fn build_fade_floor(
    layers: &[IndexedPlane],
    fade: &IndexedPlane,
    visible: Option<&IndexedPlane>,
    map: &PaletteMap,
    options: &FadeFloorOptions,
) -> Result<FadeFloor, TerrainError> {
    if options.library_cap < 1 {
        return Err(TerrainError::LibraryCap(options.library_cap));
    }
    if !(options.seam_weight.is_finite() && (0.0..=100.0).contains(&options.seam_weight)) {
        return Err(TerrainError::InvalidOption {
            key: "seam_weight",
            reason: format!("{} is outside [0, 100]", options.seam_weight),
        });
    }
    if options.cluster_iterations > 100 {
        return Err(TerrainError::InvalidOption {
            key: "cluster_iterations",
            reason: format!("{} is above 100", options.cluster_iterations),
        });
    }
    for layer in layers {
        layer.check("layers")?;
    }
    fade.check("fade")?;
    if let Some(v) = visible {
        v.check("visible")?;
    }
    let grid = HexGrid::default();
    let mut report = FadeFloorReport::default();

    // 1. Squares.
    let mut faded: BTreeSet<i32> = BTreeSet::new();
    for (at, &f) in fade.pixels.iter().enumerate() {
        if f == 0 {
            continue;
        }
        let x = i64::from(fade.origin[0]) + (at % fade.width as usize) as i64;
        let y = i64::from(fade.origin[1]) + (at / fade.width as usize) as i64;
        let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
            continue;
        };
        if let Some(q) = grid.pick_square([x, y], false) {
            faded.insert(q);
            report.fade_pixels += 1;
        }
    }
    report.fade_squares = faded.len();
    let margin = i32::try_from(options.margin_squares.min(100)).unwrap_or(100);
    let mut wanted = vec![false; SQUARES];
    for &q in &faded {
        let (c, r) = (q % 100, q / 100);
        for dr in -margin..=margin {
            for dc in -margin..=margin {
                let (c, r) = (c + dc, r + dr);
                if (0..100).contains(&c) && (0..100).contains(&r) {
                    wanted[(c + 100 * r) as usize] = true;
                }
            }
        }
    }

    // 2. Tiles.
    let shape = square_shape(grid, 5050);
    let mut tiles: Vec<Vec<u8>> = Vec::with_capacity(SQUARES);
    let mut blank = vec![true; SQUARES];
    for (q, &want) in wanted.iter().enumerate() {
        let mut tile = vec![0u8; TILE_PIXELS];
        if want && let Some(corner) = grid.square_corner(q as i32, false) {
            for &p in &shape.mask {
                let x = corner[0] + (p % TILE_WIDTH as usize) as i64;
                let y = corner[1] + (p / TILE_WIDTH as usize) as i64;
                if visible.is_some_and(|v| v.at(x, y) == 0) {
                    continue;
                }
                let index = layers
                    .iter()
                    .rev()
                    .map(|l| l.at(x, y))
                    .find(|&i| i != 0)
                    .unwrap_or(0);
                tile[p] = index;
            }
            if tile.iter().any(|&i| i != 0) {
                blank[q] = false;
                report.covered_squares += 1;
            }
        }
        tiles.push(tile);
    }

    // 3. Library: the blank tile one class, the drawn ones by the dither
    // phase (the parity of s), as the ground's.
    let class_of: Vec<usize> = (0..SQUARES)
        .map(|q| if blank[q] { 2 } else { (99 - q % 100) % 2 })
        .collect();
    let any_blank = blank.iter().any(|&b| b);
    let cap = options.library_cap + usize::from(any_blank);
    let mut built = library::build(
        tiles,
        &class_of,
        &shape,
        cap,
        options.library_method,
        options.cluster_iterations,
        options.seam_weight,
        map,
        options.jobs,
    );
    if any_blank {
        settle_blank_tile(&mut built.tiles, &mut built.squares, &blank);
    }
    let drawn_distinct = built.distinct - usize::from(any_blank);
    report.distinct_tiles = drawn_distinct;
    report.merged = drawn_distinct > options.library_cap;
    report.tiles_used = built
        .tiles
        .iter()
        .filter(|t| t.iter().any(|&i| i != 0))
        .count();
    report.substituted_squares = built.substituted;
    if report.covered_squares > 0 {
        report.mean_error = built.mean_error * SQUARES as f64 / report.covered_squares as f64;
    }
    report.worst_error = built.worst_error;
    let stats = GroundStats {
        tiles_before: SQUARES,
        distinct_tiles: built.distinct,
        exact_duplicates: SQUARES - built.distinct,
        clusters: built.clusters,
        phase_period: [2, 1],
        tiles_after: built.tiles.len(),
        substituted_squares: built.substituted,
        mean_substitution_error: built.mean_error,
        worst_substitution_error: built.worst_error,
        blank_squares: blank.iter().filter(|&&b| b).count(),
        deduplicate_time: Duration::ZERO,
        ..GroundStats::default()
    };
    debug_assert_eq!(TILE_WIDTH * TILE_HEIGHT, TILE_PIXELS as u32);
    Ok(FadeFloor {
        ground: Ground {
            tiles: built.tiles,
            squares: built.squares,
            blank_squares: blank,
            stats,
        },
        report,
    })
}
