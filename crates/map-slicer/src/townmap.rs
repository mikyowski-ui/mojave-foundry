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
//! **Crop: the rendered architecture footprint.** Per camera turn, a
//! framing pass renders the structure ids alone ([`FRAME_PASS_SCALE`]
//! times the window, no shading) over the region polygon on the ground
//! (the land's height there, else the 5th percentile of the vertex
//! heights inside it) and the entrances' anchors, grown by
//! [`FRAME_SEARCH_SHARE`] of its larger side on every side. Its
//! architecture is every pixel showing a piece rather than the land (the
//! land hides foundations), closed by [`FOOTPRINT_CLOSE_PX`] (final
//! pixels) and **cut at its necks** into units ([`FRAME_NECK_PX`]: shrunk
//! by it, the surviving cores cut into parts, every pixel given back to
//! the core nearest it along the mask): a bridge or a short causeway
//! between a town and a ruin on the shore parts them. A unit's pixels are
//! **near the region** within [`FRAME_REGION_REACH_PX`] of the region
//! polygon. A unit is kept when it holds an entrance's anchor (the
//! nearest unit within [`FRAME_ANCHOR_REACH_PX`] of it), or when at least
//! [`FRAME_MIN_INSIDE_SHARE`] of it is near the region and it is at least
//! [`FRAME_MIN_PART_SHARE`] of the largest such unit's size; stray rocks,
//! context and a ruin the walk also reaches but which holds no entrance
//! fall away. In a kept unit a piece is the town's architecture when it
//! holds an anchor or the median distance of its pixels to the region is
//! at most [`FRAME_PRUNE_DISTANCE_PX`] (a town wall just beyond the walk
//! stays; a broad ruin beside the town goes piece by piece); a unit
//! holding an anchor with less than [`FRAME_DETACHED_MAX_INSIDE_SHARE`] of
//! it near the region (a deck across a bridge) is taken whole. When a kept
//! unit touches the framing pass's edge the pass is repeated with the
//! growth doubled, up to [`FRAME_SEARCH_ROUNDS`] times. The crop is the
//! bounds of the architecture's pixels in the kept units and the anchors:
//! whole structures, roofs and towers, wherever they stand relative to the
//! region; the region's own corners do not widen the frame. The scale
//! makes those bounds fit the window less [`TownMapOptions::margin_px`] on
//! every side, centred. The final picture counts a pixel as architecture
//! only where the framing pass kept it, so a pruned ruin is masked like
//! terrain (below), never cut by the frame's edge. With no
//! architecture (no pieces) the crop falls back to the region polygon and
//! every piece vertex inside its box no more than [`BURIED`] under the
//! ground. Land more than [`TownMapOptions::land_context`] outside the box,
//! or more than [`TownMapOptions::land_drop`] under the region's median land
//! height, is left out.
//!
//! **Terrain mask.** In the final picture the architecture pixels (at least
//! half their samples on architecture pieces), closed by
//! [`FOOTPRINT_PERIMETER_CLOSE_PX`] (houses a street apart join into one
//! settlement) and with their holes filled (a walled town's yards), are the
//! town's **footprint**: the perimeter of the placed architecture. Every other covered pixel (land, context pieces) at
//! distance `d` from the footprint keeps its colour up to
//! [`TownMapOptions::terrain_keep_px`] and fades smoothly into
//! [`TownMapOptions::background_rgb`] over the next
//! [`TownMapOptions::terrain_fade_px`]: the land inside the town and
//! close around it stays, the terrain slabs beyond end in the background.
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
//! **Who is outlined** (the landmark rule). Only a structure that owns the
//! entrance: of a [`EntranceOutline::Structures`] list, or of the
//! candidates of [`EntranceOutline::Owner`], a structure is dropped when
//! it is **generic** (one of its meshes is placed at least
//! [`OWNER_GENERIC_REPEATS`] times in the picture: wall runs, deck
//! supports, pole lines, litter, ramps), is a **perimeter wall** (at least
//! [`OUTLINE_MAX_PERIMETER_SHARE`] of its pixels within
//! [`PERIMETER_BAND_PX`] of the footprint's outside, and its pixels spread
//! at least [`OUTLINE_WALL_ELONGATION`] times more along than across) or
//! shows fewer than [`OUTLINE_MIN_PIXELS`] pixels. The owner candidates are
//! the pieces whose plan box, grown by [`OWNER_REACH_UNITS`], holds the
//! anchor in plan and whose height range holds it within the same reach,
//! at least [`OWNER_MIN_SIDE_UNITS`] across (not the door leaf, a sign or a
//! pipe) and at most [`OWNER_MAX_SIDE_UNITS`] (not a whole hull or a
//! canyon); of those passing the drops, the ones whose plan area is at most
//! [`OWNER_AREA_FACTOR`] times the smallest's (the building, not the deck
//! it stands on).
//!
//! **Markers** ([`place_markers_along`]). Each anchor's long axis is the
//! principal axis of the largest structure showing a pixel within
//! [`MARKER_STRUCTURE_RADIUS_PX`] of its home (its real footprint: a
//! ship's hull, a long hall), when that structure shows at least
//! [`MARKER_STRUCTURE_MIN_PIXELS`] pixels and is elongated; else that of
//! the footprint's edge pixels within
//! [`MARKER_AXIS_REACH`] times its home's distance to the footprint's
//! outside (between [`MARKER_AXIS_MIN_RADIUS_PX`] and
//! [`MARKER_AXIS_RADIUS_PX`]): on a deck or a street the two sides run
//! along it, at a ring the edge's tangent; the picture's x when that spread
//! is less elongated than [`MARKER_AXIS_MIN_ELONGATION`]. Stacked markers
//! are laid out in a row along their group's axis, each as close as it can
//! be to its true point.
//!
//! Deterministic: one CPU render path, fixed loop orders, no threads.

use std::collections::{BTreeMap, BTreeSet};

use foundry_render::{
    Calibration, CpuRenderer, Instance, LandRaster, NO_INSTANCE, Projection, Scene, TextureSource,
    Window,
};
use nif::StaticMesh;
use quantize::{Dither, LAST_STATIC_INDEX, PaletteMap};

use crate::SliceError;

mod footprint;
mod landmark;
mod markers;

use landmark::Landmarks;

pub use markers::{place_markers, place_markers_along};

/// The framing pass renders this many times the window's size.
pub const FRAME_PASS_SCALE: u32 = 2;
/// The framing pass covers the region grown by this share of its larger
/// side on every side (doubled on each retry).
pub const FRAME_SEARCH_SHARE: f64 = 0.5;
/// Framing passes tried before the crop takes what the last one saw.
pub const FRAME_SEARCH_ROUNDS: usize = 3;
/// A unit of the architecture holding no entrance anchor is the town when
/// at least this share of its pixels lies near the region...
pub const FRAME_MIN_INSIDE_SHARE: f32 = 0.5;
/// ... and it is at least this share of the largest such part's size.
pub const FRAME_MIN_PART_SHARE: f32 = 0.02;
/// A part within this many final pixels of an entrance's anchor is the
/// town too.
pub const FRAME_ANCHOR_REACH_PX: f32 = 12.0;
/// The framing pass cuts the architecture at necks narrower than twice this
/// (final pixels): a bridge or a causeway joining the town to a ruin on the
/// shore parts them into two units, each judged on its own.
pub const FRAME_NECK_PX: f32 = 28.0;
/// A unit holding an anchor with less than this share of its pixels near
/// the region is a detached structure (a deck across a bridge): taken
/// whole, its pieces not pruned.
pub const FRAME_DETACHED_MAX_INSIDE_SHARE: f32 = 0.25;
/// A unit is over the region by its pixels within this many final pixels
/// of the region polygon (a town wall just beyond the walkable ground
/// counts).
pub const FRAME_REGION_REACH_PX: f32 = 16.0;
/// In a unit kept for lying near the region, a piece is the town's
/// architecture when it holds an entrance's anchor or the median of its
/// pixels' distances to the region is at most this (final pixels): a
/// town wall just beyond the walkable ground stays, a ruin or a shore
/// beside the town, joined to it broadly, falls away piece by piece. A
/// unit kept for an anchor alone is taken whole.
pub const FRAME_PRUNE_DISTANCE_PX: f32 = 32.0;
/// The walk ([`TownWalk`]) is cut at necks narrower than twice this many
/// sample spacings (a bridge a few samples wide).
pub const WALK_NECK_CELLS: f32 = 1.5;
/// A walk unit holds an anchor within this many sample spacings of it.
pub const WALK_ANCHOR_REACH_CELLS: i64 = 3;
/// Each walk sample covers a disc of this many spacings' radius.
pub const WALK_SAMPLE_RADIUS: f32 = 0.75;
/// The walk's grid never has more cells than this.
pub const WALK_MAX_CELLS: usize = 4_000_000;
/// Gaps between structures narrower than twice this (final pixels) are
/// closed in the footprint.
pub const FOOTPRINT_CLOSE_PX: f32 = 4.0;
/// The final footprint (the settlement's perimeter) closes gaps narrower
/// than twice this (pixels).
pub const FOOTPRINT_PERIMETER_CLOSE_PX: f32 = 16.0;
/// Width (pixels) of the footprint's outer band for the perimeter test.
pub const PERIMETER_BAND_PX: f32 = 3.0;
/// A structure with at least this share of its pixels in the outer band...
pub const OUTLINE_MAX_PERIMETER_SHARE: f32 = 0.35;
/// ... that is at least this elongated in the picture (the ratio of the
/// spreads of its pixels along and across) is a perimeter wall: never
/// outlined. A compact house at an open town's edge is not one.
pub const OUTLINE_WALL_ELONGATION: f32 = 2.5;
/// Fewer pixels than this: nothing to outline.
pub const OUTLINE_MIN_PIXELS: usize = 24;
/// A mesh placed this many times or more in the picture is generic.
pub const OWNER_GENERIC_REPEATS: usize = 3;
/// Reach (source units) of an owner's box around the entrance's anchor.
pub const OWNER_REACH_UNITS: f32 = 48.0;
/// An owner is at least this wide on its larger plan side (source units)...
pub const OWNER_MIN_SIDE_UNITS: f32 = 256.0;
/// ... and at most this (one exterior cell): a hull, a canyon or a whole
/// ship is the town or its ground, not a landmark in it.
pub const OWNER_MAX_SIDE_UNITS: f32 = 4096.0;
/// Owners kept: plan area at most this many times the smallest owner's.
pub const OWNER_AREA_FACTOR: f32 = 2.0;
/// A marker's long axis is first that of the largest structure showing a
/// pixel within this radius of it...
pub const MARKER_STRUCTURE_RADIUS_PX: f32 = 8.0;
/// ... when that structure shows at least this many pixels...
pub const MARKER_STRUCTURE_MIN_PIXELS: usize = 400;
/// ... else it is read from the footprint's edge within this many times
/// the marker's distance to the footprint's outside...
pub const MARKER_AXIS_REACH: f32 = 3.0;
/// ... but at least this many pixels...
pub const MARKER_AXIS_MIN_RADIUS_PX: f32 = 24.0;
/// ... and at most this many.
pub const MARKER_AXIS_RADIUS_PX: f32 = 160.0;
/// Below this ratio of spreads the footprint has no long axis there.
pub const MARKER_AXIS_MIN_ELONGATION: f32 = 1.3;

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
    /// The structures that own the entrance at its anchor, chosen by the
    /// renderer (module notes, "Who is outlined").
    Owner,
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
    /// Frame the rendered architecture footprint (default on; off: the
    /// region polygon, module notes "Crop").
    pub frame_architecture: bool,
    /// Fade the terrain beyond the footprint (default on).
    pub mask_terrain: bool,
    /// Terrain within this many pixels of the footprint keeps its colour
    /// (default 3).
    pub terrain_keep_px: f32,
    /// ... and fades into the background over this many more (default 10).
    pub terrain_fade_px: f32,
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
            frame_architecture: true,
            mask_terrain: true,
            terrain_keep_px: 3.0,
            terrain_fade_px: 10.0,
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
            (
                "terrain_keep_px",
                f64::from(self.terrain_keep_px),
                0.0,
                200.0,
            ),
            (
                "terrain_fade_px",
                f64::from(self.terrain_fade_px),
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

    /// The source point at height `z` that projects to picture pixel `px`
    /// (the inverse of [`TownTransform::project`] on that plane).
    pub fn unproject(&self, px: [f32; 2], z: f32) -> [f32; 3] {
        let k = self.pixels_per_unit;
        let u = (f64::from(px[0]) - self.offset[0]) / k - self.right[2] * f64::from(z);
        let v = (f64::from(px[1]) - self.offset[1]) / k - self.down[2] * f64::from(z);
        let (a, b, c, d) = (self.right[0], self.right[1], self.down[0], self.down[1]);
        let det = a * d - b * c;
        [
            ((u * d - b * v) / det) as f32,
            ((a * v - c * u) / det) as f32,
            z,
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
    /// The axis its group was laid out along (its own when alone).
    pub axis: [f32; 2],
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
    /// The structures outlined (empty for a footprint polygon).
    pub structures: Vec<u32>,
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
    /// The crop came from the architecture footprint (else the region).
    pub framed_by_architecture: bool,
    /// Framing passes rendered (every camera turn tried).
    pub frame_passes: usize,
    /// Pieces that are the town's architecture.
    pub architecture_pieces: usize,
    /// Pixels of the closed, filled footprint.
    pub footprint_pixels: usize,
    /// Covered pixels faded towards the background, and those faded fully.
    pub faded_pixels: usize,
    pub background_pixels: usize,
    /// Outline structures dropped: generic, perimeter walls, too small.
    pub outline_drops: [usize; 3],
}

impl TownMapStats {
    /// One Markdown paragraph.
    pub fn to_markdown(&self, t: &TownTransform) -> String {
        format!(
            "town map {}x{}: pitch {:.0} deg, azimuth {:.1} deg, quarter turn {} \
             (scales {:.4} / {:.4} px per unit), {} pieces, {} triangles; {} covered \
             pixels ({} structure), {:.0}% of samples shadowed, {} silhouette pixels, \
             {} palette indexes; markers: {} overlaps left, largest shift {:.1} px; \
             crop: {} ({} framing passes, {} architecture pieces), footprint {} pixels, \
             terrain faded on {} pixels ({} to the background); outline structures dropped: \
             {} generic, {} perimeter walls, {} too small\n",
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
            if self.framed_by_architecture {
                "the architecture footprint"
            } else {
                "the region"
            },
            self.frame_passes,
            self.architecture_pieces,
            self.footprint_pixels,
            self.faded_pixels,
            self.background_pixels,
            self.outline_drops[0],
            self.outline_drops[1],
            self.outline_drops[2],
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
    /// `width * height`: the town's footprint (module notes, "Terrain
    /// mask").
    pub footprint: Vec<bool>,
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

/// The walkable ground the town's entrances are reached on (optional, for
/// [`render_town_map_with_walk`]): source-space samples (`x, y`) of the
/// start pocket's reached ground, `spacing` apart.
#[derive(Debug, Clone, Copy)]
pub struct TownWalk<'a> {
    pub samples: &'a [[f32; 2]],
    pub spacing: f32,
}

/// The samples of the walk's **town units** (module notes, "Town walk"):
/// the walk cut at its necks, the units holding an entrance anchor. All
/// samples when no unit holds one.
fn town_walk(walk: &TownWalk<'_>, anchors: &[[f32; 3]]) -> Vec<[f32; 2]> {
    let pts: Vec<[f32; 2]> = walk
        .samples
        .iter()
        .copied()
        .filter(|p| p.iter().all(|c| c.is_finite()))
        .collect();
    if pts.is_empty() || walk.spacing.is_nan() || walk.spacing <= 0.0 {
        return pts;
    }
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let anchors_2d = anchors
        .iter()
        .map(|a| [a[0], a[1]])
        .filter(|a| a.iter().all(|c| c.is_finite()));
    for p in pts.iter().copied().chain(anchors_2d) {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    // One cell per sample spacing, two cells of border; never more than
    // WALK_MAX_CELLS cells (the cell grows instead).
    let mut cell = walk.spacing;
    let dims = |cell: f32| {
        (
            ((b[2] - b[0]) / cell) as usize + 5,
            ((b[3] - b[1]) / cell) as usize + 5,
        )
    };
    while dims(cell).0 * dims(cell).1 > WALK_MAX_CELLS {
        cell *= 1.5;
    }
    let (w, h) = dims(cell);
    let at = |p: [f32; 2]| -> usize {
        let x = (((p[0] - b[0]) / cell) as usize + 2).min(w - 1);
        let y = (((p[1] - b[1]) / cell) as usize + 2).min(h - 1);
        y * w + x
    };
    let mut mask = vec![false; w * h];
    for &p in &pts {
        mask[at(p)] = true;
    }
    let closed = footprint::close(&mask, w, h, 1.0);
    let (label, units) = footprint::split_necks(&closed, w, h, WALK_NECK_CELLS);
    let mut anchored = vec![false; units as usize + 1];
    for a in anchors {
        let c = at([a[0], a[1]]);
        let (cx, cy) = ((c % w) as i64, (c / w) as i64);
        let r = WALK_ANCHOR_REACH_CELLS;
        let mut best: Option<(i64, u32)> = None;
        for dy in -r..=r {
            for dx in -r..=r {
                let (x, y) = (cx + dx, cy + dy);
                if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
                    continue;
                }
                let l = label[y as usize * w + x as usize];
                let d = dx * dx + dy * dy;
                if l != 0 && d <= r * r && best.is_none_or(|(bd, bl)| d < bd || (d == bd && l < bl))
                {
                    best = Some((d, l));
                }
            }
        }
        if let Some((_, l)) = best {
            anchored[l as usize] = true;
        }
    }
    if std::env::var_os("MF_TOWNMAP_DEBUG").is_some() {
        let mut size = vec![0usize; units as usize + 1];
        for &p in &pts {
            size[label[at(p)] as usize] += 1;
        }
        for l in 1..=units as usize {
            if size[l] > 0 {
                eprintln!(
                    "townmap walk unit {l}: {} samples, anchored {}",
                    size[l], anchored[l]
                );
            }
        }
    }
    if !anchored.iter().any(|a| *a) {
        return pts;
    }
    pts.into_iter()
        .filter(|&p| anchored[label[at(p)] as usize])
        .collect()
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
    let (right, down, _) = TownTransform::camera(azimuth, options.pitch_deg);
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
    fit(b, azimuth, quarter, options)
}

/// The camera at `azimuth` whose crop fits view bounds `b` (`right · p`,
/// `down · p` minima and maxima, source units) to the window less the
/// margin, centred.
fn fit(b: [f64; 4], azimuth: f64, quarter: u8, options: &TownMapOptions) -> Option<TownTransform> {
    let (right, down, forward) = TownTransform::camera(azimuth, options.pitch_deg);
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

/// What the framing passes of one camera turn found.
struct Framing {
    transform: TownTransform,
    /// Per piece: the town's architecture.
    architecture: Vec<bool>,
    passes: usize,
    /// Where the kept units lie, in the last framing pass's pixels.
    kept: PassMask,
}

/// The architecture (per piece) and the kept units a framing chose.
type FramedTown = (Vec<bool>, PassMask);

/// A mask in a framing pass's pixels: pixel `(i, j)` covers view
/// positions `[(x0 + i) / k, (x0 + i + 1) / k)` (and so on down).
#[derive(Debug, Clone)]
struct PassMask {
    k: f64,
    origin: [f64; 2],
    width: usize,
    height: usize,
    mask: Vec<bool>,
}

impl PassMask {
    /// Whether the view position `v` (`right · p`, `down · p`) lies on the
    /// mask; off the pass is off the mask.
    fn at(&self, v: [f64; 2]) -> bool {
        let (x, y) = (
            (v[0] * self.k - self.origin[0]).floor(),
            (v[1] * self.k - self.origin[1]).floor(),
        );
        x >= 0.0
            && y >= 0.0
            && (x as usize) < self.width
            && (y as usize) < self.height
            && self.mask[y as usize * self.width + x as usize]
    }
}

/// The framing passes of one camera turn (module notes, "Crop"): `scene`
/// holds `land_instances` land instances, then the pieces. `None` when no
/// part of the architecture is the town.
#[allow(clippy::too_many_arguments)]
fn frame_by_architecture(
    scene: &Scene<'_>,
    land_instances: usize,
    pieces: usize,
    region_points: &[[f32; 3]],
    walk: Option<(&[[f32; 3]], f32)>,
    anchors: &[[f32; 3]],
    azimuth: f64,
    quarter: u8,
    options: &TownMapOptions,
) -> Result<Option<Framing>, SliceError> {
    let (right, down, forward) = TownTransform::camera(azimuth, options.pitch_deg);
    let view = |p: [f32; 3]| -> [f64; 2] {
        let p = p.map(f64::from);
        [
            right[0] * p[0] + right[1] * p[1] + right[2] * p[2],
            down[0] * p[0] + down[1] * p[1] + down[2] * p[2],
        ]
    };
    let mut b0 = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for &p in region_points.iter().chain(anchors) {
        let v = view(p);
        if v.iter().all(|c| c.is_finite()) {
            b0 = [
                b0[0].min(v[0]),
                b0[1].min(v[1]),
                b0[2].max(v[0]),
                b0[3].max(v[1]),
            ];
        }
    }
    if !b0[0].is_finite() || pieces == 0 {
        return Ok(None);
    }
    let side = (b0[2] - b0[0]).max(b0[3] - b0[1]).max(1.0);
    let m = f64::from(options.margin_px);
    // The final scale the region alone would give: converts final pixels
    // to the framing pass's.
    let k_final = ((f64::from(options.width) - 2.0 * m) / (b0[2] - b0[0]).max(1.0))
        .min((f64::from(options.height) - 2.0 * m) / (b0[3] - b0[1]).max(1.0));
    let (w1, h1) = (
        (options.width * FRAME_PASS_SCALE) as usize,
        (options.height * FRAME_PASS_SCALE) as usize,
    );
    let calibration = Calibration {
        supersample: 1,
        alpha_threshold: 0.5,
        ..Calibration::default()
    };
    let mut grow = FRAME_SEARCH_SHARE;
    for round in 0..FRAME_SEARCH_ROUNDS {
        let passes = round + 1;
        let g = grow * side;
        let b = [b0[0] - g, b0[1] - g, b0[2] + g, b0[3] + g];
        let k1 = (w1 as f64 / (b[2] - b[0])).min(h1 as f64 / (b[3] - b[1]));
        let x0 = (k1 * b[0]).floor();
        let y0 = (k1 * b[1]).floor();
        let projection = Projection::orthographic(&calibration, right, down, forward, k1)?;
        let mut renderer = CpuRenderer::with_projection(&calibration, projection)?;
        let (out, ids) = renderer.render_with_ids(
            scene,
            Window::Rect {
                x: x0 as i32,
                y: y0 as i32,
                width: w1 as u32,
                height: h1 as u32,
            },
        )?;
        let piece_of = |i: usize| -> Option<usize> {
            let id = ids[i];
            (out.rgba[i * 4 + 3] != 0 && id != NO_INSTANCE && id as usize >= land_instances)
                .then(|| id as usize - land_instances)
                .filter(|&k| k < pieces)
        };
        let arch: Vec<bool> = (0..w1 * h1).map(|i| piece_of(i).is_some()).collect();
        let to_pass = k1 / k_final.max(1e-12);
        let closed = footprint::close(&arch, w1, h1, FOOTPRINT_CLOSE_PX * to_pass as f32);
        let (label, parts) =
            footprint::split_necks(&closed, w1, h1, FRAME_NECK_PX * to_pass as f32);
        let poly: Vec<[f32; 2]> = region_points
            .iter()
            .map(|&p| {
                let v = view(p);
                [(k1 * v[0] - x0) as f32, (k1 * v[1] - y0) as f32]
            })
            .collect();
        let poly_box = poly.iter().fold(
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
            |b, p| {
                [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ]
            },
        );
        let over_region = |q: [f32; 2]| {
            if poly.len() >= 3 {
                inside_polygon(&poly, q)
            } else {
                q[0] >= poly_box[0]
                    && q[0] <= poly_box[2]
                    && q[1] >= poly_box[1]
                    && q[1] <= poly_box[3]
            }
        };
        // Near the region: over it (or, given the walk, over its town
        // units' samples) or within the reach of it.
        let over: Vec<bool> = match walk {
            None => (0..w1 * h1)
                .map(|i| over_region([(i % w1) as f32 + 0.5, (i / w1) as f32 + 0.5]))
                .collect(),
            Some((samples, radius)) => {
                let mut m = vec![false; w1 * h1];
                let r = f64::from(radius) * k1;
                for &p in samples {
                    let v = view(p);
                    let (cx, cy) = (k1 * v[0] - x0, k1 * v[1] - y0);
                    let (lx, ly) = (
                        (cx - r).floor().max(0.0) as usize,
                        (cy - r).floor().max(0.0) as usize,
                    );
                    let hx = ((cx + r).ceil().max(0.0) as usize).min(w1);
                    let hy = ((cy + r).ceil().max(0.0) as usize).min(h1);
                    for y in ly..hy {
                        for x in lx..hx {
                            if (x as f64 + 0.5 - cx).hypot(y as f64 + 0.5 - cy) <= r {
                                m[y * w1 + x] = true;
                            }
                        }
                    }
                }
                m
            }
        };
        let to_region = footprint::squared_distance(&over, w1, h1);
        let near_r = FRAME_REGION_REACH_PX * to_pass as f32;
        let n = parts as usize + 1;
        let (mut total, mut inside) = (vec![0usize; n], vec![0usize; n]);
        let mut edge = vec![false; n];
        for i in 0..w1 * h1 {
            let l = label[i] as usize;
            if l == 0 {
                continue;
            }
            let (x, y) = (i % w1, i / w1);
            if x == 0 || y == 0 || x + 1 == w1 || y + 1 == h1 {
                edge[l] = true;
            }
            if arch[i] {
                total[l] += 1;
                if to_region[i] <= near_r * near_r {
                    inside[l] += 1;
                }
            }
        }
        let town_like =
            |l: usize| total[l] > 0 && inside[l] as f32 >= FRAME_MIN_INSIDE_SHARE * total[l] as f32;
        let largest = (1..n)
            .filter(|&l| town_like(l))
            .map(|l| total[l])
            .max()
            .unwrap_or(0);
        let mut kept = vec![false; n];
        let mut anchored = vec![0usize; n];
        for l in 1..n {
            kept[l] = town_like(l) && total[l] as f32 >= FRAME_MIN_PART_SHARE * largest as f32;
        }
        // The part nearest each anchor, within reach.
        let reach = f64::from(FRAME_ANCHOR_REACH_PX) * to_pass;
        for &a in anchors {
            let v = view(a);
            let (ax, ay) = (k1 * v[0] - x0, k1 * v[1] - y0);
            if !(ax.is_finite() && ay.is_finite()) {
                continue;
            }
            let mut best: Option<(f64, usize)> = None;
            let lo_x = (ax - reach).floor().max(0.0) as usize;
            let lo_y = (ay - reach).floor().max(0.0) as usize;
            let hi_x = ((ax + reach).ceil().max(0.0) as usize).min(w1);
            let hi_y = ((ay + reach).ceil().max(0.0) as usize).min(h1);
            for y in lo_y..hi_y {
                for x in lo_x..hi_x {
                    let l = label[y * w1 + x] as usize;
                    if l == 0 {
                        continue;
                    }
                    let d = (x as f64 + 0.5 - ax).hypot(y as f64 + 0.5 - ay);
                    if d <= reach && best.is_none_or(|(bd, bl)| d < bd || (d == bd && l < bl)) {
                        best = Some((d, l));
                    }
                }
            }
            if let Some((_, l)) = best {
                kept[l] = true;
                anchored[l] += 1;
            }
        }
        if let Some(dir) = std::env::var_os("MF_TOWNMAP_DEBUG_DIR") {
            // A probe: the framing pass's units (kept bright, pruned dark),
            // the region in magenta, as a PPM (no output changes).
            let mut ppm = format!("P6 {w1} {h1} 255\n").into_bytes();
            for i in 0..w1 * h1 {
                let l = label[i] as usize;
                let c = if over[i] && l == 0 {
                    [120, 0, 120]
                } else if l == 0 {
                    [0, 0, 0]
                } else {
                    let j = (l as u32).wrapping_mul(2_654_435_761);
                    let base = [
                        (j & 0xff) as u8,
                        ((j >> 8) & 0xff) as u8,
                        ((j >> 16) & 0xff) as u8,
                    ];
                    let f = if kept[l] { 1.0 } else { 0.35 };
                    base.map(|v| (f32::from(v.max(60)) * f) as u8)
                };
                ppm.extend_from_slice(&c);
            }
            let path =
                std::path::Path::new(&dir).join(format!("townmap-units-{quarter}-{passes}.ppm"));
            let _ = std::fs::write(path, ppm);
        }
        if std::env::var_os("MF_TOWNMAP_DEBUG").is_some() {
            // A probe: every unit as the rule reads it (no output changes).
            for l in 1..n {
                if total[l] > 0 {
                    eprintln!(
                        "townmap turn {quarter} pass {passes}: unit {l}: {} px, {:.2} near the \
                         region, {} anchors, edge {}, kept {}",
                        total[l],
                        inside[l] as f32 / total[l] as f32,
                        anchored[l],
                        edge[l],
                        kept[l]
                    );
                }
            }
        }
        if !kept.iter().any(|&k| k) {
            return Ok(None);
        }
        if round + 1 < FRAME_SEARCH_ROUNDS && (1..n).any(|l| kept[l] && edge[l]) {
            grow *= 2.0;
            continue;
        }
        let mut vb = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        // Per piece: its pixels, those near the region, whether it is in a
        // kept unit and whether it holds an entrance's anchor.
        let mut piece_total = vec![0usize; pieces];
        // Per piece, its pixels' distances to the region (pass pixels).
        let mut piece_far: Vec<Vec<f32>> = vec![Vec::new(); pieces];
        let mut piece_kept_unit = vec![false; pieces];
        let mut piece_anchor = vec![false; pieces];
        // A unit kept for its anchor alone (a detached deck across a bridge)
        // is taken whole.
        let whole: Vec<bool> = (0..n)
            .map(|l| {
                anchored[l] > 0
                    && (inside[l] as f32) < FRAME_DETACHED_MAX_INSIDE_SHARE * total[l] as f32
            })
            .collect();
        for i in 0..w1 * h1 {
            if let Some(k) = piece_of(i) {
                piece_total[k] += 1;
                piece_far[k].push(to_region[i].sqrt());
                piece_kept_unit[k] |= kept[label[i] as usize] && label[i] != 0;
                piece_anchor[k] |= whole[label[i] as usize] && label[i] != 0;
            }
        }
        for &a in anchors {
            let v = view(a);
            let (ax, ay) = (k1 * v[0] - x0, k1 * v[1] - y0);
            if !(ax.is_finite() && ay.is_finite()) {
                continue;
            }
            let lo_x = (ax - reach).floor().max(0.0) as usize;
            let lo_y = (ay - reach).floor().max(0.0) as usize;
            let hi_x = ((ax + reach).ceil().max(0.0) as usize).min(w1);
            let hi_y = ((ay + reach).ceil().max(0.0) as usize).min(h1);
            for y in lo_y..hi_y {
                for x in lo_x..hi_x {
                    if (x as f64 + 0.5 - ax).hypot(y as f64 + 0.5 - ay) <= reach
                        && let Some(k) = piece_of(y * w1 + x)
                    {
                        piece_anchor[k] = true;
                    }
                }
            }
        }
        let prune_r = FRAME_PRUNE_DISTANCE_PX * to_pass as f32;
        let architecture: Vec<bool> = (0..pieces)
            .map(|k| {
                piece_kept_unit[k]
                    && (piece_anchor[k] || {
                        let d = &mut piece_far[k];
                        d.sort_by(f32::total_cmp);
                        d.get(d.len() / 2).is_some_and(|&m| m <= prune_r)
                    })
            })
            .collect();
        if std::env::var_os("MF_TOWNMAP_DEBUG").is_some() {
            let pruned: Vec<usize> = (0..pieces)
                .filter(|&k| piece_kept_unit[k] && !architecture[k])
                .collect();
            eprintln!(
                "townmap turn {quarter}: {} pieces in kept units, {} pruned far from the region \
                 ({} px)",
                piece_kept_unit.iter().filter(|v| **v).count(),
                pruned.len(),
                pruned.iter().map(|&k| piece_total[k]).sum::<usize>()
            );
        }
        let mut town_px = vec![false; w1 * h1];
        for i in 0..w1 * h1 {
            let Some(k) = piece_of(i) else { continue };
            if !architecture[k] || !kept[label[i] as usize] {
                continue;
            }
            town_px[i] = true;
            let (x, y) = ((i % w1) as f64 + x0, (i / w1) as f64 + y0);
            vb = [
                vb[0].min(x / k1),
                vb[1].min(y / k1),
                vb[2].max((x + 1.0) / k1),
                vb[3].max((y + 1.0) / k1),
            ];
        }
        for &a in anchors {
            let v = view(a);
            if v.iter().all(|c| c.is_finite()) {
                vb = [
                    vb[0].min(v[0]),
                    vb[1].min(v[1]),
                    vb[2].max(v[0]),
                    vb[3].max(v[1]),
                ];
            }
        }
        // The kept units, grown by a pass pixel and a half so that their
        // edges survive the final render's finer sampling.
        let to_unit = footprint::squared_distance(&town_px, w1, h1);
        let kept_mask = PassMask {
            k: k1,
            origin: [x0, y0],
            width: w1,
            height: h1,
            mask: to_unit.iter().map(|d| *d <= 2.25).collect(),
        };
        return Ok(fit(vb, azimuth, quarter, options).map(|transform| Framing {
            transform,
            architecture,
            passes,
            kept: kept_mask,
        }));
    }
    Ok(None)
}

/// Renders the town map (module notes).
pub fn render_town_map(
    input: &TownMapInput<'_>,
    palette: &PaletteMap,
    options: &TownMapOptions,
) -> Result<TownMap, SliceError> {
    render_town_map_with_walk(input, None, palette, options)
}

/// [`render_town_map`] with the walk the entrances are reached on: the
/// architecture is judged near the walk's town units rather than near the
/// region polygon (module notes, "Town walk"). `None` is
/// [`render_town_map`].
pub fn render_town_map_with_walk(
    input: &TownMapInput<'_>,
    walk: Option<&TownWalk<'_>>,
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

    // The scene: the land first, then the pieces.
    let mut instances: Vec<Instance<'_>> = Vec::new();
    let mut ids: Vec<u32> = Vec::new();
    if let Some(mesh) = &land_mesh {
        instances.push(Instance::new(mesh, Instance::IDENTITY, input.textures));
        ids.push(LAND_STRUCTURE);
    }
    let land_instances = instances.len();
    for piece in input.pieces {
        instances.push(
            Instance::new(piece.mesh, piece.transform, input.textures)
                .with_two_sided(piece.two_sided)
                .with_alpha_cutoff(piece.alpha_cutoff),
        );
        ids.push(piece.structure);
    }
    // Anchor at the origin: screen = k · (right · p).
    let scene = Scene {
        anchor: [0.0, 0.0, 0.0],
        instances,
    };

    // The camera: the gameplay orientation, and the quarter turn, each
    // framed by the architecture footprint (else the region).
    let anchors: Vec<[f32; 3]> = input
        .entrances
        .iter()
        .map(|e| e.anchor)
        .filter(|a| a.iter().all(|c| c.is_finite()))
        .collect();
    // The walk's town units, at the ground's height (as the region is).
    let walk_points: Option<Vec<[f32; 3]>> = walk.map(|w| {
        town_walk(w, &anchors)
            .into_iter()
            .map(|p| [p[0], p[1], ground_at(p[0], p[1])])
            .collect()
    });
    let walk_radius = walk.map_or(0.0, |w| WALK_SAMPLE_RADIUS * w.spacing);
    let base = GAMEPLAY_UP_AZIMUTH_DEG - options.world_yaw_deg;
    let mut frame_passes = 0usize;
    let mut candidates: Vec<(TownTransform, Option<FramedTown>)> = Vec::new();
    for (azimuth, quarter) in [(base, 0u8), (base + 90.0, 1)] {
        if quarter == 1 && !options.allow_quarter_turn {
            break;
        }
        let by_architecture = if options.frame_architecture {
            frame_by_architecture(
                &scene,
                land_instances,
                input.pieces.len(),
                &region_points,
                walk_points.as_ref().map(|w| (w.as_slice(), walk_radius)),
                &anchors,
                azimuth,
                quarter,
                options,
            )?
        } else {
            None
        };
        if let Some(found) = by_architecture {
            frame_passes += found.passes;
            candidates.push((found.transform, Some((found.architecture, found.kept))));
        } else if let Some(t) = framed(
            input.pieces,
            &region_points,
            bbox,
            &ground_at,
            azimuth,
            quarter,
            options,
        ) {
            candidates.push((t, None));
        } else if quarter == 0 {
            return Err(SliceError::Config("town map region has no extent".into()));
        }
    }
    let mut scale_by_turn = [0.0; 2];
    for (t, _) in &candidates {
        scale_by_turn[usize::from(t.quarter_turn)] = t.pixels_per_unit;
    }
    let mut chosen = 0;
    if candidates.len() > 1
        && candidates[1].0.pixels_per_unit > candidates[0].0.pixels_per_unit * QUARTER_TURN_GAIN
    {
        chosen = 1;
    }
    let (mut transform, framing) = candidates.swap_remove(chosen);
    let (architecture, kept_units) = match framing {
        Some((a, k)) => (Some(a), Some(k)),
        None => (None, None),
    };
    let framed_by_architecture = architecture.is_some();
    // Without a footprint framing every piece counts as architecture.
    let architecture = architecture.unwrap_or_else(|| vec![true; input.pieces.len()]);
    let arch_instance: Vec<bool> = (0..scene.instances.len())
        .map(|i| i >= land_instances && architecture[i - land_instances])
        .collect();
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
    // The window's corner is at -offset · f.
    let x0 = (-transform.offset[0] * f64::from(f)).round();
    let y0 = (-transform.offset[1] * f64::from(f)).round();
    // The render works in whole pixels: put the exact offset back.
    transform.offset = [-x0 / f64::from(f), -y0 / f64::from(f)];
    if std::env::var_os("MF_TOWNMAP_DEBUG").is_some() {
        let poly: Vec<String> = region_points
            .iter()
            .map(|&p| {
                let q = transform.project(p);
                format!("{:.1},{:.1}", q[0], q[1])
            })
            .collect();
        eprintln!("townmap region px: {}", poly.join(" "));
        let src: Vec<String> = input
            .region
            .iter()
            .map(|p| format!("{:.0},{:.0}", p[0], p[1]))
            .collect();
        eprintln!("townmap region source: {}", src.join(" "));
        let anchors_src: Vec<String> = input
            .entrances
            .iter()
            .map(|e| format!("{:.0},{:.0},{:.0}", e.anchor[0], e.anchor[1], e.anchor[2]))
            .collect();
        eprintln!("townmap anchors source: {}", anchors_src.join(" "));
    }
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
        framed_by_architecture,
        frame_passes,
        architecture_pieces: if framed_by_architecture {
            architecture.iter().filter(|a| **a).count()
        } else {
            0
        },
        ..TownMapStats::default()
    };
    let arch_sample: Vec<bool> = sample_ids
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            output.rgba[i * 4 + 3] != 0
                && id != NO_INSTANCE
                && arch_instance.get(id as usize).copied().unwrap_or(false)
        })
        .collect();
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
    let mut arch_px: Vec<bool> = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f32; 3];
            let mut n = 0usize;
            let mut arch_n = 0usize;
            let mut votes: BTreeMap<u32, usize> = BTreeMap::new();
            let mut best: Option<(f32, [f32; 3])> = None;
            for sy in 0..fu {
                for sx in 0..fu {
                    let i = (y * fu + sy) * bw + x * fu + sx;
                    if output.rgba[i * 4 + 3] == 0 {
                        continue;
                    }
                    n += 1;
                    arch_n += usize::from(arch_sample[i]);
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
            arch_px[at] = 2 * arch_n >= fu * fu
                && kept_units.as_ref().is_none_or(|kept| {
                    let k = transform.pixels_per_unit;
                    kept.at([
                        (x as f64 + 0.5 - transform.offset[0]) / k,
                        (y as f64 + 0.5 - transform.offset[1]) / k,
                    ])
                });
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

    // The footprint (module notes, "Terrain mask") and how much of each
    // pixel stays: 1 on the footprint and near it, 0 far from it.
    let footprint = footprint::fill_holes(
        &footprint::close(&arch_px, w, h, FOOTPRINT_PERIMETER_CLOSE_PX),
        w,
        h,
    );
    stats.footprint_pixels = footprint.iter().filter(|f| **f).count();
    let keep: Vec<f32> = if options.mask_terrain && stats.footprint_pixels > 0 {
        let d2 = footprint::squared_distance(&footprint, w, h);
        let (k0, span) = (options.terrain_keep_px, options.terrain_fade_px);
        (0..w * h)
            .map(|i| {
                if arch_px[i] {
                    return 1.0;
                }
                let d = d2[i].sqrt();
                if d <= k0 {
                    1.0
                } else if span <= 0.0 || d >= k0 + span {
                    0.0
                } else {
                    let t = (d - k0) / span;
                    1.0 - t * t * (3.0 - 2.0 * t)
                }
            })
            .collect()
    } else {
        vec![1.0; w * h]
    };

    // Levels and saturation over the covered pixels that stay.
    let mut lumas: Vec<f32> = (0..w * h)
        .filter(|&i| coverage[i] >= 0.5 && keep[i] >= 0.5)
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
        // Blend partial pixels, and the terrain beyond the footprint,
        // towards the background.
        let a = coverage[i].min(1.0) * keep[i];
        colour[i] = [0, 1, 2].map(|k| background[k] + (c[k] - background[k]) * a);
        if coverage[i] > 0.0 && keep[i] < 1.0 {
            stats.faded_pixels += 1;
            if keep[i] <= 0.0 {
                stats.background_pixels += 1;
            }
        }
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
                if coverage[at] < 0.5 || keep[at] < 0.5 {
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

    // Entrance outlines: who owns each entrance (module notes, "Who is
    // outlined").
    let landmarks = Landmarks::new(input.pieces, &owner, &footprint, w, h);
    let mut outlines = Vec::new();
    for (e, entrance) in input.entrances.iter().enumerate() {
        let owners: Option<BTreeSet<u32>> = match &entrance.outline {
            EntranceOutline::Structures(list) => {
                Some(landmarks.keep(list.iter().copied(), &mut stats.outline_drops))
            }
            EntranceOutline::Owner => {
                Some(landmarks.owners(entrance.anchor, &mut stats.outline_drops))
            }
            _ => None,
        };
        let inside: Vec<bool> = match &entrance.outline {
            EntranceOutline::None => continue,
            EntranceOutline::Structures(_) | EntranceOutline::Owner => {
                let set = owners.clone().unwrap_or_default();
                if set.is_empty() {
                    continue;
                }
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
            structures: owners.map(|o| o.into_iter().collect()).unwrap_or_default(),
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

    // Markers, spread along the footprint's long axis where they stack.
    let anchors: Vec<[f32; 2]> = input
        .entrances
        .iter()
        .map(|e| transform.project(e.anchor))
        .collect();
    let inset = f64::from(options.marker_inset_px);
    let outside: Vec<bool> = footprint.iter().map(|f| !f).collect();
    let to_outside = footprint::squared_distance(&outside, w, h);
    let edge: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            footprint[i]
                && ((x > 0 && outside[i - 1])
                    || (x + 1 < w && outside[i + 1])
                    || (y > 0 && outside[i - w])
                    || (y + 1 < h && outside[i + w]))
        })
        .collect();
    let axes: Vec<[f32; 2]> = anchors
        .iter()
        .map(|p| {
            let home = [
                f64::from(p[0]).clamp(inset, (w as f64 - inset).max(inset)) as f32,
                f64::from(p[1]).clamp(inset, (h as f64 - inset).max(inset)) as f32,
            ];
            let at = (home[1] as usize).min(h - 1) * w + (home[0] as usize).min(w - 1);
            let d = to_outside[at].sqrt();
            let radius =
                (MARKER_AXIS_REACH * d).clamp(MARKER_AXIS_MIN_RADIUS_PX, MARKER_AXIS_RADIUS_PX);
            landmarks
                .under(
                    &owner,
                    w,
                    h,
                    home,
                    MARKER_STRUCTURE_RADIUS_PX,
                    MARKER_STRUCTURE_MIN_PIXELS,
                )
                .filter(|(_, ratio)| *ratio >= MARKER_AXIS_MIN_ELONGATION)
                .or_else(|| {
                    footprint::principal_axis(&edge, w, h, home, radius)
                        .filter(|(_, ratio)| *ratio >= MARKER_AXIS_MIN_ELONGATION)
                })
                .map_or([1.0, 0.0], |(axis, _)| axis)
        })
        .collect();
    let (markers, overlaps) = place_markers_along(
        &anchors,
        &axes,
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
        footprint,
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
