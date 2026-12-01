//! The town map picture of a hub: the whole exterior seen from a steep
//! near-top-down orthographic camera in bright daylight, cropped to the
//! region of interest, quantized to the palette's static colours, with a
//! thin outline around each entrance's structure and the entrance markers
//! projected exactly and pulled apart where they would overlap.
//!
//! Everything here is plain data in, plain data out: the caller hands the
//! placed meshes ([`TownPiece`]), optionally the land ([`LandRaster`],
//! `map_terrain::land_raster`), the region to frame, the entrances and the
//! palette; [`render_town_map`] returns the indexed picture, the transform
//! ([`TownTransform::project`] maps any source point to a picture pixel),
//! the outline masks and the marker placements. No identifier, model name
//! or town is special: every rule reads geometry only.
//!
//! **Space.** Every input point is in one source space `S`. The gameplay
//! maps were drawn from `S` turned clockwise by
//! [`TownMapOptions::world_yaw_deg`] (`mir::WorldYaw`); the town camera
//! looks the way the gameplay screen does after that turn (its screen-up
//! on the ground is the gameplay screen's, 33.7 degrees east of the turned
//! north), so the player recognises the layout. A caller whose points are
//! already turned passes 0.
//!
//! **Camera.** Orthographic, pitched [`TownMapOptions::pitch_deg`] below
//! the horizon (default 60, 55 to 70). When the framed region is far from
//! the window's aspect, a quarter turn of the camera (90 degrees
//! clockwise) is tried too and kept when it fills the window by more than
//! [`QUARTER_TURN_GAIN`] (scale): [`TownTransform::quarter_turn`]. In a
//! near-square window the pitch's foreshortening is what differs between
//! the two: a region long across the gameplay view frames up to
//! `1 / sin(pitch)` larger turned so that it runs up the picture.
//!
//! **Crop.** The picture's bounds are those of the region polygon on the
//! ground (the land's height there, else the 5th percentile of the vertex
//! heights inside it) and of every piece vertex standing inside the
//! region's bounding box no more than [`BURIED`] under the ground: roofs
//! and towers rising out of the region count, foundations do not, and
//! context outside it is drawn but does not widen the frame. Land more
//! than [`TownMapOptions::land_context`] outside the box, or more than
//! [`TownMapOptions::land_drop`] under the region's median land height, is
//! left out. The scale makes those bounds fit the
//! window less [`TownMapOptions::margin_px`] on every side, centred.
//!
//! **Daylight.** A high key light from the picture's upper left, strong
//! ambient (lifted shadows), cast shadows from a sun-view depth pass
//! (percentage closer over 3 x 3, darkening at most
//! [`TownMapOptions::shadow_strength`]), a lift of surfaces standing above
//! the ground ([`TownMapOptions::height_lift`], roofs read brighter than
//! the ground they stand on), a small value variation per structure so
//! neighbouring shacks part, then an exposure that puts the median luma of
//! the covered pixels at [`MEDIAN_LUMA`] (scaled 0.6 to 2.5 times) with highlights
//! rolled off softly above 0.72, and a saturation lift.
//!
//! **Resolve.** Rendered [`TownMapOptions::supersample`] times larger at
//! one sample per pixel, averaged down (pixels less than half covered blend
//! towards the background colour), then a light unsharp mask on luma so
//! edges stay crisp, then the lines, then the palette (static indexes 1 to
//! 228, light ordered dither at picture coordinates).
//!
//! **Lines.** With [`TownMapOptions::silhouette`], a pixel whose neighbour
//! (4-connected) belongs to another structure standing at least
//! [`SILHOUETTE_STEP`] units higher is darkened: a thin dark line on the
//! low side of every drop from a structure to the ground or to a lower
//! structure, which separates the big shapes at 1x. Entrance outlines
//! ([`EntranceOutline`]) are found from the id buffer: the structure's
//! mask is the pixels whose samples mostly belong to it (or, for a
//! footprint, whose surface point lies inside the polygon and is not
//! land); its outer ring is darkened and its inner ring lightened, so the
//! two-pixel line reads on dark ground and on bright roofs alike.
//!
//! Deterministic: one CPU render path, fixed loop orders, no threads.

use std::collections::BTreeMap;

use foundry_render::{
    Calibration, CpuRenderer, Instance, LandRaster, NO_INSTANCE, Projection, Scene, TextureSource,
    Window,
};
use nif::StaticMesh;
use quantize::{Dither, LAST_STATIC_INDEX, PaletteMap};

use crate::SliceError;

/// Azimuth (degrees clockwise from north) of the gameplay screen's up
/// direction on the ground, in the turned world: the null space of the
/// Fallout 2 screen matrix's ground part, `(2, 3)` east and north.
pub const GAMEPLAY_UP_AZIMUTH_DEG: f64 = 33.690_067_525_979_78;
/// The least gain in scale for which the quarter-turned camera is kept.
pub const QUARTER_TURN_GAIN: f64 = 1.05;
/// Height step (source units) that draws a silhouette line.
pub const SILHOUETTE_STEP: f32 = 48.0;
/// The luma the exposure gives the median covered pixel.
pub const MEDIAN_LUMA: f32 = 0.46;
/// A vertex more than this under the ground (source units) does not
/// widen the crop: foundations and buried skirts.
pub const BURIED: f32 = 64.0;
/// The structure id [`render_town_map`] gives the land.
pub const LAND_STRUCTURE: u32 = u32::MAX - 1;

/// One placed mesh of the hub's exterior.
#[derive(Clone, Copy)]
pub struct TownPiece<'a> {
    pub mesh: &'a StaticMesh,
    /// Mesh to source placement (`mir::Transform::matrix`).
    pub transform: [[f32; 4]; 3],
    /// The structure it belongs to: any number the caller chooses (a
    /// reference index, say); entrance outlines name these.
    pub structure: u32,
    /// Draw both faces (as `foundry_render::Instance::two_sided`).
    pub two_sided: bool,
    /// Alpha test cutoff of its blended and masked materials.
    pub alpha_cutoff: Option<f32>,
}

/// What an entrance's outline goes around.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum EntranceOutline {
    /// No outline.
    #[default]
    None,
    /// The structures (ids of [`TownPiece::structure`]) that make up the
    /// building holding the entrance.
    Structures(Vec<u32>),
    /// A source-space footprint polygon (`x, y`): every non-land surface
    /// standing inside it.
    Footprint(Vec<[f32; 2]>),
}

/// One entrance of the town map.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TownEntrance {
    /// The marker's anchor in source space.
    pub anchor: [f32; 3],
    pub outline: EntranceOutline,
}

/// The town map's dials.
#[derive(Debug, Clone, PartialEq)]
pub struct TownMapOptions {
    /// The picture (the engine's window onto its 453 x 444 frame).
    pub width: u32,
    pub height: u32,
    /// Camera pitch below the horizon, 55 to 70 degrees (default 60).
    pub pitch_deg: f64,
    /// The turn of the gameplay maps (module notes, "Space").
    pub world_yaw_deg: f64,
    /// Try the quarter-turned camera too (default on).
    pub allow_quarter_turn: bool,
    /// Pixels kept free on every side by the crop (default 4).
    pub margin_px: u32,
    /// Rendering scale before the downsample, 1 to 4 (default 3).
    pub supersample: u32,
    /// Darkening of a fully shadowed pixel, 0 to 0.8 (default 0.32).
    pub shadow_strength: f32,
    /// Value step between the ground and a surface 400 units or more above
    /// it, 0 to 0.5 (default 0.14): the ground darkened by 30% of it, the
    /// high surface lightened by 70%.
    pub height_lift: f32,
    /// Value spread between structures, 0 to 0.3 (default 0.08).
    pub structure_variation: f32,
    /// Saturation multiplier after the levels, 0.5 to 2 (default 1.12).
    pub saturation: f32,
    /// Unsharp mask amount on luma, 0 to 2 (default 0.45).
    pub sharpen: f32,
    /// Dark silhouette lines between structures and what lies below them
    /// (default on).
    pub silhouette: bool,
    /// Darkening of a silhouette pixel, 0 to 1 (default 0.38).
    pub silhouette_strength: f32,
    /// Ordered dither strength in Oklab lightness (default 0.012).
    pub dither_strength: f32,
    /// Land samples more than this under the median land height inside
    /// the region are left out (default 1500 units): pits and world edges
    /// hanging down the picture.
    pub land_drop: f32,
    /// Land is drawn this far outside the region's box (default 800).
    pub land_context: f32,
    /// Where nothing is drawn (default a dark earth).
    pub background_rgb: [u8; 3],
    /// Least spacing between two markers' anchors, pixels (default 18).
    pub marker_spacing_px: f32,
    /// Most a marker may move from its true position, pixels (default 14).
    pub marker_max_shift_px: f32,
    /// A marker stays this far inside the window, pixels (default 8).
    pub marker_inset_px: f32,
}

impl Default for TownMapOptions {
    fn default() -> Self {
        TownMapOptions {
            width: 450,
            height: 442,
            pitch_deg: 60.0,
            world_yaw_deg: 0.0,
            allow_quarter_turn: true,
            margin_px: 4,
            supersample: 3,
            shadow_strength: 0.32,
            height_lift: 0.14,
            structure_variation: 0.08,
            saturation: 1.12,
            sharpen: 0.45,
            silhouette: true,
            silhouette_strength: 0.38,
            dither_strength: 0.012,
            land_drop: 1500.0,
            land_context: 800.0,
            background_rgb: [52, 46, 38],
            marker_spacing_px: 18.0,
            marker_max_shift_px: 14.0,
            marker_inset_px: 8.0,
        }
    }
}

impl TownMapOptions {
    /// Checks every dial.
    pub fn validate(&self) -> Result<(), String> {
        if !(16..=4096).contains(&self.width) || !(16..=4096).contains(&self.height) {
            return Err(format!(
                "town map {} x {} is out of range",
                self.width, self.height
            ));
        }
        if !(1..=4).contains(&self.supersample) {
            return Err("town map supersample must be 1 to 4".into());
        }
        if 2 * self.margin_px + 8 > self.width.min(self.height) {
            return Err("town map margin leaves no picture".into());
        }
        for (key, v, lo, hi) in [
            ("pitch_deg", self.pitch_deg, 55.0, 70.0),
            ("world_yaw_deg", self.world_yaw_deg, -1.0e6, 1.0e6),
            ("shadow_strength", f64::from(self.shadow_strength), 0.0, 0.8),
            ("height_lift", f64::from(self.height_lift), 0.0, 0.5),
            (
                "structure_variation",
                f64::from(self.structure_variation),
                0.0,
                0.3,
            ),
            ("saturation", f64::from(self.saturation), 0.5, 2.0),
            ("sharpen", f64::from(self.sharpen), 0.0, 2.0),
            (
                "silhouette_strength",
                f64::from(self.silhouette_strength),
                0.0,
                1.0,
            ),
            ("dither_strength", f64::from(self.dither_strength), 0.0, 0.2),
            (
                "marker_spacing_px",
                f64::from(self.marker_spacing_px),
                0.0,
                200.0,
            ),
            (
                "marker_max_shift_px",
                f64::from(self.marker_max_shift_px),
                0.0,
                200.0,
            ),
            (
                "marker_inset_px",
                f64::from(self.marker_inset_px),
                0.0,
                200.0,
            ),
            ("land_drop", f64::from(self.land_drop), 0.0, 1.0e6),
            ("land_context", f64::from(self.land_context), 0.0, 1.0e6),
        ] {
            if !(v.is_finite() && (lo..=hi).contains(&v)) {
                return Err(format!("town map {key} {v} is outside [{lo}, {hi}]"));
            }
        }
        Ok(())
    }
}

/// Source space to picture pixels: the camera and the crop.
#[derive(Debug, Clone, PartialEq)]
pub struct TownTransform {
    pub width: u32,
    pub height: u32,
    pub pitch_deg: f64,
    /// Azimuth of the picture's up direction on the ground, degrees
    /// clockwise from north in source space `S`.
    pub azimuth_deg: f64,
    /// 0: the gameplay orientation; 1: turned a quarter clockwise.
    pub quarter_turn: u8,
    /// Picture pixels per source unit.
    pub pixels_per_unit: f64,
    right: [f64; 3],
    down: [f64; 3],
    forward: [f64; 3],
    /// Picture position of the source origin.
    offset: [f64; 2],
}

impl TownTransform {
    fn camera(azimuth_deg: f64, pitch_deg: f64) -> ([f64; 3], [f64; 3], [f64; 3]) {
        let (sa, ca) = azimuth_deg.to_radians().sin_cos();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        // Horizontal look direction (east, north), right of it, view.
        let f = [sa, ca];
        let right = [ca, -sa, 0.0];
        let down = [-sp * f[0], -sp * f[1], -cp];
        let forward = [cp * f[0], cp * f[1], -sp];
        (right, down, forward)
    }

    /// The picture pixel (x right, y down, continuous: pixel `(i, j)`
    /// covers `[i, i + 1) x [j, j + 1)`) of a source point.
    pub fn project(&self, p: [f32; 3]) -> [f32; 2] {
        let p = p.map(f64::from);
        let d = |v: [f64; 3]| v[0] * p[0] + v[1] * p[1] + v[2] * p[2];
        let k = self.pixels_per_unit;
        [
            (k * d(self.right) + self.offset[0]) as f32,
            (k * d(self.down) + self.offset[1]) as f32,
        ]
    }

    /// Depth of a source point along the view (source units, larger is
    /// farther); used to sort and test.
    pub fn depth(&self, p: [f32; 3]) -> f64 {
        let p = p.map(f64::from);
        self.forward[0] * p[0] + self.forward[1] * p[1] + self.forward[2] * p[2]
    }
}

/// One marker: where its anchor truly projects and where it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkerPlacement {
    pub true_px: [f32; 2],
    pub placed_px: [f32; 2],
    /// Distance between the two.
    pub shift_px: f32,
    /// The true position lay outside the window's inset and was pulled in.
    pub pulled_inside: bool,
}

/// The outline drawn around one entrance's structure.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineMask {
    pub entrance: usize,
    /// `width * height`: 0 none, 1 the inner (light) ring, 2 the outer
    /// (dark) ring.
    pub mask: Vec<u8>,
    /// Pixels of the structure itself.
    pub structure_pixels: usize,
    pub inner_pixels: usize,
    pub outer_pixels: usize,
}

/// What the renderer did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TownMapStats {
    pub pieces: usize,
    pub triangles: u32,
    pub skipped_triangles: u32,
    /// Picture pixels with geometry (at least half covered).
    pub covered_pixels: usize,
    /// Covered pixels showing a piece rather than the land.
    pub structure_pixels: usize,
    /// Share of covered samples in shadow.
    pub shadowed_share: f32,
    pub silhouette_pixels: usize,
    pub distinct_indexes: usize,
    /// The scale each camera turn would have had: `[0°, 90°]` (0 when not
    /// tried).
    pub scale_by_turn: [f64; 2],
    /// Marker pairs still closer than the spacing after placement.
    pub marker_overlaps: usize,
    pub max_marker_shift_px: f32,
    pub missing_textures: Vec<String>,
}

impl TownMapStats {
    /// One Markdown paragraph.
    pub fn to_markdown(&self, t: &TownTransform) -> String {
        format!(
            "town map {}x{}: pitch {:.0} deg, azimuth {:.1} deg, quarter turn {} \
             (scales {:.4} / {:.4} px per unit), {} pieces, {} triangles; {} covered \
             pixels ({} structure), {:.0}% of samples shadowed, {} silhouette pixels, \
             {} palette indexes; markers: {} overlaps left, largest shift {:.1} px\n",
            t.width,
            t.height,
            t.pitch_deg,
            t.azimuth_deg,
            t.quarter_turn,
            self.scale_by_turn[0],
            self.scale_by_turn[1],
            self.pieces,
            self.triangles,
            self.covered_pixels,
            self.structure_pixels,
            100.0 * self.shadowed_share,
            self.silhouette_pixels,
            self.distinct_indexes,
            self.marker_overlaps,
            self.max_marker_shift_px,
        )
    }
}

/// The town map picture and everything the layer needs from it.
#[derive(Debug, Clone, PartialEq)]
pub struct TownMap {
    pub width: u32,
    pub height: u32,
    /// `width * height` palette indexes, 1 to 228, never 0.
    pub indexed: Vec<u8>,
    pub transform: TownTransform,
    pub outlines: Vec<OutlineMask>,
    /// One per entrance, in order.
    pub markers: Vec<MarkerPlacement>,
    pub stats: TownMapStats,
}

impl TownMap {
    /// The picture centred in a `frame_width` by `frame_height` frame (the
    /// engine's 453 x 444), the border filled with `fill`; and the offset
    /// of the picture in it (add it to marker positions).
    pub fn framed(&self, frame_width: u32, frame_height: u32, fill: u8) -> (Vec<u8>, [u32; 2]) {
        let (fw, fh) = (frame_width.max(self.width), frame_height.max(self.height));
        let off = [(fw - self.width) / 2, (fh - self.height) / 2];
        let mut out = vec![fill; (fw * fh) as usize];
        for y in 0..self.height {
            let src = (y * self.width) as usize;
            let dst = ((y + off[1]) * fw + off[0]) as usize;
            out[dst..dst + self.width as usize]
                .copy_from_slice(&self.indexed[src..src + self.width as usize]);
        }
        (out, off)
    }
}

/// Everything [`render_town_map`] draws.
pub struct TownMapInput<'a> {
    pub pieces: &'a [TownPiece<'a>],
    /// The land, drawn under the pieces (structure [`LAND_STRUCTURE`]).
    pub land: Option<&'a LandRaster>,
    /// The region to frame: a source-space polygon (`x, y`), at least one
    /// point (its bounding box is what counts).
    pub region: &'a [[f32; 2]],
    pub entrances: &'a [TownEntrance],
    pub textures: &'a dyn TextureSource,
}

fn place(m: &[[f32; 4]; 3], p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
}

fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// A small, stable hash of a structure id to `[-1, 1]`.
fn jitter(id: u32) -> f32 {
    let mut x = u64::from(id).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 32;
    ((x & 0xFFFF) as f32 / 32767.5) - 1.0
}

fn inside_polygon(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0];
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// Pulls markers apart (module notes): each pair closer than `spacing` is
/// pushed apart along the line between them (by index when they coincide),
/// each marker held within `max_shift` of its true position and inside
/// `[inset, width - inset] x [inset, height - inset]`; relaxed in a fixed
/// order for at most 400 rounds. Returns the placements and the pairs still
/// too close.
pub fn place_markers(
    points: &[[f32; 2]],
    width: u32,
    height: u32,
    spacing: f32,
    max_shift: f32,
    inset: f32,
) -> (Vec<MarkerPlacement>, usize) {
    let lo = [f64::from(inset), f64::from(inset)];
    let hi = [
        (f64::from(width) - f64::from(inset)).max(lo[0]),
        (f64::from(height) - f64::from(inset)).max(lo[1]),
    ];
    // The anchors pulled inside the window first: that move is forced.
    let truth: Vec<[f64; 2]> = points.iter().map(|p| p.map(f64::from)).collect();
    let home: Vec<[f64; 2]> = truth
        .iter()
        .map(|p| [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1])])
        .collect();
    let mut x = home.clone();
    let s = f64::from(spacing);
    let reach = f64::from(max_shift);
    let n = x.len();
    let hold = |k: usize, mut p: [f64; 2]| {
        let d = [p[0] - home[k][0], p[1] - home[k][1]];
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if l > reach && l > 0.0 {
            p = [home[k][0] + d[0] * reach / l, home[k][1] + d[1] * reach / l];
        }
        [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1])]
    };
    for _ in 0..400 {
        let mut moved = false;
        for i in 0..n {
            for j in i + 1..n {
                let d = [x[j][0] - x[i][0], x[j][1] - x[i][1]];
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
                if l >= s - 1e-9 {
                    continue;
                }
                let dir = if l > 1e-9 {
                    [d[0] / l, d[1] / l]
                } else {
                    // Coincident: a fixed direction per pair.
                    let a = (i * 7 + j * 13) as f64;
                    [a.cos(), a.sin()]
                };
                let push = 0.5 * (s - l) + 1e-6;
                let (xi, xj) = (x[i], x[j]);
                x[i] = hold(i, [xi[0] - dir[0] * push, xi[1] - dir[1] * push]);
                x[j] = hold(j, [xj[0] + dir[0] * push, xj[1] + dir[1] * push]);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut overlaps = 0;
    for i in 0..n {
        for j in i + 1..n {
            let l = ((x[j][0] - x[i][0]).powi(2) + (x[j][1] - x[i][1]).powi(2)).sqrt();
            if l < s - 1e-3 {
                overlaps += 1;
            }
        }
    }
    let placements = (0..n)
        .map(|k| {
            let shift = ((x[k][0] - truth[k][0]).powi(2) + (x[k][1] - truth[k][1]).powi(2)).sqrt();
            MarkerPlacement {
                true_px: points[k],
                placed_px: [x[k][0] as f32, x[k][1] as f32],
                shift_px: shift as f32,
                pulled_inside: home[k] != truth[k],
            }
        })
        .collect();
    (placements, overlaps)
}

/// The camera at `azimuth` with its crop (module notes, "Crop").
fn framed(
    pieces: &[TownPiece<'_>],
    region_points: &[[f32; 3]],
    bbox: [f32; 4],
    ground_at: &dyn Fn(f32, f32) -> f32,
    azimuth: f64,
    quarter: u8,
    options: &TownMapOptions,
) -> Option<TownTransform> {
    let (right, down, forward) = TownTransform::camera(azimuth, options.pitch_deg);
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut add = |p: [f32; 3]| {
        let p = p.map(f64::from);
        let x = right[0] * p[0] + right[1] * p[1] + right[2] * p[2];
        let y = down[0] * p[0] + down[1] * p[1] + down[2] * p[2];
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    };
    for &p in region_points {
        add(p);
    }
    for piece in pieces {
        for primitive in &piece.mesh.primitives {
            for &v in &primitive.positions {
                let q = place(&piece.transform, v);
                if q.iter().all(|c| c.is_finite())
                    && q[0] >= bbox[0]
                    && q[0] <= bbox[2]
                    && q[1] >= bbox[1]
                    && q[1] <= bbox[3]
                    && q[2] >= ground_at(q[0], q[1]) - BURIED
                {
                    add(q);
                }
            }
        }
    }
    let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
    if !(bw.is_finite() && bh.is_finite()) {
        return None;
    }
    let m = f64::from(options.margin_px);
    let (aw, ah) = (
        f64::from(options.width) - 2.0 * m,
        f64::from(options.height) - 2.0 * m,
    );
    let k = (aw / bw.max(1e-6)).min(ah / bh.max(1e-6));
    if !(k.is_finite() && k > 0.0) {
        return None;
    }
    let centre = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    Some(TownTransform {
        width: options.width,
        height: options.height,
        pitch_deg: options.pitch_deg,
        azimuth_deg: azimuth.rem_euclid(360.0),
        quarter_turn: quarter,
        pixels_per_unit: k,
        right,
        down,
        forward,
        offset: [
            f64::from(options.width) / 2.0 - k * centre[0],
            f64::from(options.height) / 2.0 - k * centre[1],
        ],
    })
}

/// Renders the town map (module notes).
pub fn render_town_map(
    input: &TownMapInput<'_>,
    palette: &PaletteMap,
    options: &TownMapOptions,
) -> Result<TownMap, SliceError> {
    options.validate().map_err(SliceError::Config)?;
    if input.region.is_empty()
        || input
            .region
            .iter()
            .any(|p| !p.iter().all(|c| c.is_finite()))
    {
        return Err(SliceError::Config(
            "town map region is empty or not finite".into(),
        ));
    }
    if let Some(land) = input.land {
        land.validate().map_err(SliceError::Config)?;
    }
    let mut bbox = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for p in input.region {
        bbox = [
            bbox[0].min(p[0]),
            bbox[1].min(p[1]),
            bbox[2].max(p[0]),
            bbox[3].max(p[1]),
        ];
    }
    let in_box = |q: [f32; 3], grow: f32| {
        q[0] >= bbox[0] - grow
            && q[0] <= bbox[2] + grow
            && q[1] >= bbox[1] - grow
            && q[1] <= bbox[3] + grow
    };
    // The land, less what lies far outside the region or sinks far under
    // its typical height (pits and world edges the source hides).
    let land: Option<LandRaster> = input.land.map(|l| {
        let mut l = l.clone();
        let mut inside: Vec<f32> = Vec::new();
        let at = |l: &LandRaster, k: usize| {
            [
                l.origin[0] + (k % l.columns) as f32 * l.cell,
                l.origin[1] + (k / l.columns) as f32 * l.cell,
            ]
        };
        for k in 0..l.heights.len() {
            let p = at(&l, k);
            if l.heights[k].is_finite() && in_box([p[0], p[1], 0.0], 0.0) {
                inside.push(l.heights[k]);
            }
        }
        inside.sort_by(f32::total_cmp);
        let median = inside.get(inside.len() / 2).copied();
        for k in 0..l.heights.len() {
            let p = at(&l, k);
            let sunk = median.is_some_and(|m| l.heights[k] < m - options.land_drop);
            if sunk || !in_box([p[0], p[1], 0.0], options.land_context) {
                l.heights[k] = f32::NAN;
            }
        }
        l
    });
    let land_mesh = land.as_ref().and_then(LandRaster::to_mesh);
    // The region's floor without land: the 5th percentile of the heights
    // of the vertices inside it (a deep foundation does not count).
    let mut zs: Vec<f32> = Vec::new();
    for piece in input.pieces {
        for primitive in &piece.mesh.primitives {
            for &v in &primitive.positions {
                let q = place(&piece.transform, v);
                if q[2].is_finite() && in_box(q, 0.0) {
                    zs.push(q[2]);
                }
            }
        }
    }
    zs.sort_by(f32::total_cmp);
    let floor = zs.get(zs.len() / 20).copied().unwrap_or(0.0);
    let ground_at =
        |x: f32, y: f32| -> f32 { land.as_ref().and_then(|l| l.height(x, y)).unwrap_or(floor) };
    let region_points: Vec<[f32; 3]> = input
        .region
        .iter()
        .map(|p| [p[0], p[1], ground_at(p[0], p[1])])
        .collect();

    // The camera: the gameplay orientation, and the quarter turn.
    let base = GAMEPLAY_UP_AZIMUTH_DEG - options.world_yaw_deg;
    let straight = framed(
        input.pieces,
        &region_points,
        bbox,
        &ground_at,
        base,
        0,
        options,
    )
    .ok_or_else(|| SliceError::Config("town map region has no extent".into()))?;
    let mut scale_by_turn = [straight.pixels_per_unit, 0.0];
    let mut transform = straight;
    if options.allow_quarter_turn
        && let Some(turned) = framed(
            input.pieces,
            &region_points,
            bbox,
            &ground_at,
            base + 90.0,
            1,
            options,
        )
    {
        scale_by_turn[1] = turned.pixels_per_unit;
        if turned.pixels_per_unit > transform.pixels_per_unit * QUARTER_TURN_GAIN {
            transform = turned;
        }
    }

    // The scene: the land first, then the pieces.
    let mut instances: Vec<Instance<'_>> = Vec::new();
    let mut ids: Vec<u32> = Vec::new();
    if let Some(mesh) = &land_mesh {
        instances.push(Instance::new(mesh, Instance::IDENTITY, input.textures));
        ids.push(LAND_STRUCTURE);
    }
    for piece in input.pieces {
        instances.push(
            Instance::new(piece.mesh, piece.transform, input.textures)
                .with_two_sided(piece.two_sided)
                .with_alpha_cutoff(piece.alpha_cutoff),
        );
        ids.push(piece.structure);
    }
    let f = options.supersample;
    let (w, h) = (options.width as usize, options.height as usize);
    let (bw, bh) = (w * f as usize, h * f as usize);
    let k = transform.pixels_per_unit * f64::from(f);
    // Key light from the picture's upper left and high (map axes s, t, e
    // = x, -y, z).
    let (right, down) = (transform.right, transform.down);
    let up_h = {
        let v = [-down[0], -down[1]];
        let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-9);
        [v[0] / l, v[1] / l]
    };
    let sun = {
        let v = [
            -0.45 * right[0] + 0.6 * up_h[0],
            -0.45 * right[1] + 0.6 * up_h[1],
            2.2,
        ];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let calibration = Calibration {
        supersample: 1,
        alpha_threshold: 0.5,
        key_light_direction: [sun[0] as f32, -sun[1] as f32, sun[2] as f32],
        key_light_intensity: 0.5,
        ambient: 0.48,
        ..Calibration::default()
    };
    let projection = Projection::orthographic(&calibration, right, down, transform.forward, k)?;
    let mut renderer = CpuRenderer::with_projection(&calibration, projection.clone())?;
    // Anchor at the origin: screen = k · (right · p), so the window's
    // corner is at -offset · f.
    let scene = Scene {
        anchor: [0.0, 0.0, 0.0],
        instances,
    };
    let x0 = (-transform.offset[0] * f64::from(f)).round();
    let y0 = (-transform.offset[1] * f64::from(f)).round();
    // The render works in whole pixels: put the exact offset back.
    transform.offset = [-x0 / f64::from(f), -y0 / f64::from(f)];
    let window = Window::Rect {
        x: x0 as i32,
        y: y0 as i32,
        width: bw as u32,
        height: bh as u32,
    };
    let (output, sample_ids) = renderer.render_with_ids(&scene, window)?;
    let mut stats = TownMapStats {
        pieces: input.pieces.len(),
        triangles: output.triangles,
        skipped_triangles: output.skipped_triangles,
        scale_by_turn,
        missing_textures: output.missing_textures.clone(),
        ..TownMapStats::default()
    };
    let structure_of = |i: u32| -> u32 {
        if i == NO_INSTANCE {
            NO_INSTANCE
        } else {
            ids.get(i as usize).copied().unwrap_or(NO_INSTANCE)
        }
    };
    let sample_structure: Vec<u32> = sample_ids.iter().map(|&i| structure_of(i)).collect();
    // Every covered sample's source point.
    let tile = f64::from(projection.tile_units());
    let storey = f64::from(projection.storey_units());
    let point_of = |i: usize| -> Option<[f32; 3]> {
        let d = output.depth[i];
        if !d.is_finite() {
            return None;
        }
        let q = [
            (x0 as i64 + (i % bw) as i64) as f32 + 0.5,
            (y0 as i64 + (i / bw) as i64) as f32 + 0.5,
        ];
        let ste = projection.unproject(q, d);
        Some([
            (f64::from(ste[0]) * tile) as f32,
            (-f64::from(ste[1]) * tile) as f32,
            (f64::from(ste[2]) * storey) as f32,
        ])
    };
    let points: Vec<Option<[f32; 3]>> = (0..bw * bh).map(point_of).collect();

    // Cast shadows: a sun-view depth pass over the receivers.
    let lit = sun_visibility(
        &scene,
        &calibration,
        sun,
        &points,
        transform.pixels_per_unit * f64::from(f),
    )?;
    let mut shadowed = 0usize;
    let mut covered_samples = 0usize;

    // Shading at the rendered size.
    let mut rgb: Vec<[f32; 3]> = vec![[0.0; 3]; bw * bh];
    for i in 0..bw * bh {
        if output.rgba[i * 4 + 3] == 0 {
            continue;
        }
        covered_samples += 1;
        let mut c = [0, 1, 2].map(|k| f32::from(output.rgba[i * 4 + k]) / 255.0);
        let v = lit.get(i).copied().unwrap_or(1.0);
        if v < 0.5 {
            shadowed += 1;
        }
        let shade = 1.0 - options.shadow_strength * (1.0 - v);
        let mut factor = shade;
        if let Some(p) = points[i] {
            let above = (p[2] - ground_at(p[0], p[1])).max(0.0);
            // Ground a little darker, high surfaces lighter: roofs part from
            // the ground they stand on.
            factor *= 1.0 + options.height_lift * ((above / 400.0).min(1.0) - 0.3);
        }
        let s = sample_structure[i];
        if s != LAND_STRUCTURE && s != NO_INSTANCE {
            factor *= 1.0 + options.structure_variation * jitter(s);
        }
        for ch in &mut c {
            *ch *= factor;
        }
        rgb[i] = c;
    }
    stats.shadowed_share = if covered_samples > 0 {
        shadowed as f32 / covered_samples as f32
    } else {
        0.0
    };

    // Downsample.
    let fu = f as usize;
    let mut colour: Vec<[f32; 3]> = vec![[0.0; 3]; w * h];
    let mut coverage: Vec<f32> = vec![0.0; w * h];
    let mut owner: Vec<u32> = vec![NO_INSTANCE; w * h];
    let mut height_px: Vec<f32> = vec![f32::NEG_INFINITY; w * h];
    let mut point_px: Vec<Option<[f32; 3]>> = vec![None; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f32; 3];
            let mut n = 0usize;
            let mut votes: BTreeMap<u32, usize> = BTreeMap::new();
            let mut best: Option<(f32, [f32; 3])> = None;
            for sy in 0..fu {
                for sx in 0..fu {
                    let i = (y * fu + sy) * bw + x * fu + sx;
                    if output.rgba[i * 4 + 3] == 0 {
                        continue;
                    }
                    n += 1;
                    for k in 0..3 {
                        sum[k] += rgb[i][k];
                    }
                    *votes.entry(sample_structure[i]).or_insert(0) += 1;
                    if let Some(p) = points[i]
                        && best.is_none_or(|(d, _)| output.depth[i] < d)
                    {
                        best = Some((output.depth[i], p));
                    }
                }
            }
            let at = y * w + x;
            if n == 0 {
                continue;
            }
            colour[at] = sum.map(|v| v / n as f32);
            coverage[at] = n as f32 / (fu * fu) as f32;
            owner[at] = votes
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                .map_or(NO_INSTANCE, |(id, _)| *id);
            if let Some((_, p)) = best {
                height_px[at] = p[2];
                point_px[at] = Some(p);
            }
        }
    }

    // Levels and saturation over the covered pixels.
    let mut lumas: Vec<f32> = (0..w * h)
        .filter(|&i| coverage[i] >= 0.5)
        .map(|i| luma(colour[i]))
        .collect();
    lumas.sort_by(f32::total_cmp);
    let pick = |q: f32| -> f32 {
        if lumas.is_empty() {
            return q;
        }
        lumas[((lumas.len() - 1) as f32 * q) as usize]
    };
    // Exposure: the median to MEDIAN_LUMA, highlights rolled off above 0.72.
    let median = pick(0.5).max(0.02);
    let exposure = (MEDIAN_LUMA / median).clamp(0.6, 2.5);
    let roll = |x: f32| -> f32 {
        if x <= 0.72 {
            x
        } else {
            0.72 + 0.24 * (1.0 - (-(x - 0.72) / 0.24).exp())
        }
    };
    let background = options.background_rgb.map(|c| f32::from(c) / 255.0);
    for i in 0..w * h {
        let c = colour[i];
        let l = luma(c);
        let target = roll(l * exposure);
        let scale = if l > 1e-4 { target / l } else { 1.0 };
        let mut c = c.map(|v| v * scale);
        let l2 = luma(c);
        for ch in &mut c {
            *ch = (l2 + (*ch - l2) * options.saturation).clamp(0.0, 1.0);
        }
        // Blend partial pixels towards the background.
        let a = coverage[i].min(1.0);
        colour[i] = [0, 1, 2].map(|k| background[k] + (c[k] - background[k]) * a);
        if coverage[i] >= 0.5 {
            stats.covered_pixels += 1;
            if owner[i] != LAND_STRUCTURE && owner[i] != NO_INSTANCE {
                stats.structure_pixels += 1;
            }
        }
    }

    // Unsharp mask on luma.
    if options.sharpen > 0.0 {
        let l: Vec<f32> = colour.iter().map(|c| luma(*c)).collect();
        let mut out = colour.clone();
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                let mut n = 0.0;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                        if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                            sum += l[yy as usize * w + xx as usize];
                            n += 1.0;
                        }
                    }
                }
                let at = y * w + x;
                let delta = options.sharpen * (l[at] - sum / n);
                out[at] = colour[at].map(|v| (v + delta).clamp(0.0, 1.0));
            }
        }
        colour = out;
    }

    // Silhouette lines on the low side of every drop.
    if options.silhouette {
        let mut dark = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let at = y * w + x;
                if coverage[at] < 0.5 {
                    continue;
                }
                let here = height_px[at];
                for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                    let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                    if xx < 0 || yy < 0 || xx as usize >= w || yy as usize >= h {
                        continue;
                    }
                    let n = yy as usize * w + xx as usize;
                    if owner[n] == owner[at]
                        || owner[n] == LAND_STRUCTURE
                        || owner[n] == NO_INSTANCE
                        || coverage[n] < 0.5
                    {
                        continue;
                    }
                    if height_px[n] - here >= SILHOUETTE_STEP {
                        dark[at] = true;
                        break;
                    }
                }
            }
        }
        for (i, d) in dark.iter().enumerate() {
            if *d {
                colour[i] = colour[i].map(|v| v * (1.0 - options.silhouette_strength));
                stats.silhouette_pixels += 1;
            }
        }
    }

    // Entrance outlines.
    let mut outlines = Vec::new();
    for (e, entrance) in input.entrances.iter().enumerate() {
        let inside: Vec<bool> = match &entrance.outline {
            EntranceOutline::None => continue,
            EntranceOutline::Structures(list) => {
                let set: std::collections::BTreeSet<u32> = list.iter().copied().collect();
                let mut m = vec![false; w * h];
                for y in 0..h {
                    for x in 0..w {
                        let mut hits = 0;
                        for sy in 0..fu {
                            for sx in 0..fu {
                                let i = (y * fu + sy) * bw + x * fu + sx;
                                if output.rgba[i * 4 + 3] != 0 && set.contains(&sample_structure[i])
                                {
                                    hits += 1;
                                }
                            }
                        }
                        m[y * w + x] = 2 * hits >= fu * fu;
                    }
                }
                m
            }
            EntranceOutline::Footprint(polygon) => (0..w * h)
                .map(|i| {
                    owner[i] != LAND_STRUCTURE
                        && owner[i] != NO_INSTANCE
                        && point_px[i].is_some_and(|p| inside_polygon(polygon, [p[0], p[1]]))
                })
                .collect(),
        };
        let mut mask = vec![0u8; w * h];
        let (mut inner, mut outer) = (0, 0);
        let structure_pixels = inside.iter().filter(|v| **v).count();
        for y in 0..h {
            for x in 0..w {
                let at = y * w + x;
                let mut border = false;
                for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                    let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                    let other = if xx < 0 || yy < 0 || xx as usize >= w || yy as usize >= h {
                        false
                    } else {
                        inside[yy as usize * w + xx as usize]
                    };
                    if other != inside[at] {
                        border = true;
                    }
                }
                if border {
                    if inside[at] {
                        mask[at] = 1;
                        inner += 1;
                    } else {
                        mask[at] = 2;
                        outer += 1;
                    }
                }
            }
        }
        outlines.push(OutlineMask {
            entrance: e,
            mask,
            structure_pixels,
            inner_pixels: inner,
            outer_pixels: outer,
        });
    }
    const LIGHT: [f32; 3] = [0.93, 0.88, 0.66];
    for o in &outlines {
        for (i, m) in o.mask.iter().enumerate() {
            match m {
                1 => colour[i] = [0, 1, 2].map(|k| colour[i][k] + (LIGHT[k] - colour[i][k]) * 0.7),
                2 => colour[i] = colour[i].map(|v| v * 0.35),
                _ => {}
            }
        }
    }

    // The palette.
    let rgba: Vec<u8> = colour
        .iter()
        .flat_map(|c| {
            let [r, g, b] = c.map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8);
            [r, g, b, 255]
        })
        .collect();
    let capped = palette.capped(LAST_STATIC_INDEX)?;
    let indexed = quantize::quantize_at(
        &rgba,
        options.width,
        options.height,
        &capped,
        Dither::Ordered {
            strength: options.dither_strength,
        },
        [0, 0],
    )?;
    let mut used = [false; 256];
    for &i in &indexed {
        used[i as usize] = true;
    }
    stats.distinct_indexes = used.iter().filter(|u| **u).count();

    // Markers.
    let anchors: Vec<[f32; 2]> = input
        .entrances
        .iter()
        .map(|e| transform.project(e.anchor))
        .collect();
    let (markers, overlaps) = place_markers(
        &anchors,
        options.width,
        options.height,
        options.marker_spacing_px,
        options.marker_max_shift_px,
        options.marker_inset_px,
    );
    stats.marker_overlaps = overlaps;
    stats.max_marker_shift_px = markers.iter().map(|m| m.shift_px).fold(0.0, f32::max);

    Ok(TownMap {
        width: options.width,
        height: options.height,
        indexed,
        transform,
        outlines,
        markers,
        stats,
    })
}

/// Per covered sample, how lit it is by the key light (1 lit, 0 in
/// shadow): a depth pass from the sun over the receivers, percentage closer
/// over 3 x 3.
fn sun_visibility(
    scene: &Scene<'_>,
    calibration: &Calibration,
    sun: [f64; 3],
    points: &[Option<[f32; 3]>],
    density: f64,
) -> Result<Vec<f32>, SliceError> {
    // A camera looking along -sun.
    let forward = sun.map(|v| -v);
    let helper = if forward[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        v.map(|c| c / l)
    };
    let right = norm(cross(forward, helper));
    let down = norm(cross(forward, right));
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in points.iter().flatten() {
        let p = p.map(f64::from);
        let x = right[0] * p[0] + right[1] * p[1] + right[2] * p[2];
        let y = down[0] * p[0] + down[1] * p[1] + down[2] * p[2];
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    if !b[0].is_finite() {
        return Ok(vec![1.0; points.len()]);
    }
    let side = 2048.0;
    let k = (0.75 * density)
        .min(side / (b[2] - b[0]).max(1.0))
        .min(side / (b[3] - b[1]).max(1.0));
    let projection = Projection::orthographic(calibration, right, down, forward, k)?;
    let mut renderer = CpuRenderer::with_projection(calibration, projection.clone())?;
    let x0 = (b[0] * k).floor() as i32 - 2;
    let y0 = (b[1] * k).floor() as i32 - 2;
    let width = ((b[2] - b[0]) * k).ceil() as u32 + 5;
    let height = ((b[3] - b[1]) * k).ceil() as u32 + 5;
    let out = renderer.render_with_ids(
        scene,
        Window::Rect {
            x: x0,
            y: y0,
            width,
            height,
        },
    )?;
    let map = out.0;
    let units = f64::from(calibration.units_per_metre);
    // Bias: 6 source units plus a slope term of two texels.
    let bias = (6.0 + 2.0 / k) / units;
    let (mw, mh) = (map.width as i64, map.height as i64);
    Ok(points
        .iter()
        .map(|p| {
            let Some(p) = p else { return 1.0 };
            let p = p.map(f64::from);
            let sx = k * (right[0] * p[0] + right[1] * p[1] + right[2] * p[2]) - f64::from(x0);
            let sy = k * (down[0] * p[0] + down[1] * p[1] + down[2] * p[2]) - f64::from(y0);
            let d = (forward[0] * p[0] + forward[1] * p[1] + forward[2] * p[2]) / units;
            let (cx, cy) = (sx.floor() as i64, sy.floor() as i64);
            let mut lit = 0.0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (x, y) = (cx + dx, cy + dy);
                    if x < 0 || y < 0 || x >= mw || y >= mh {
                        lit += 1.0;
                        continue;
                    }
                    let stored = f64::from(map.depth[(y * mw + x) as usize]);
                    if !stored.is_finite() || d <= stored + bias {
                        lit += 1.0;
                    }
                }
            }
            lit / 9.0
        })
        .collect())
}

#[cfg(test)]
mod tests;
