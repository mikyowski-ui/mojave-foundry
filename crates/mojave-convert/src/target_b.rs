//! Target B's options: `render_target`, the `[backdrop]` table and the
//! districts of a layer map (`docs/contracts.md` section 12). Parsed,
//! merged, validated and keyed here; the map stage reads them through
//! [`crate::Inputs::backdrop`] and [`crate::Inputs::districts`]
//! (`crate::backdrop_stage`, `crate::layer`).
//!
//! **Where they are set**, as for the readability dials
//! ([`crate::readability`]):
//!
//! - `render_target = "tiles" | "backdrop"` in a slice file, at the top level
//!   of a layer file (under every map's own keys), in `[all_maps]` and in a
//!   `[[maps]]` entry (over them), and `--render-target` on `map`, `all` and
//!   `estimate`, which wins over every file.
//! - `[backdrop]` in the same places (a table: `[all_maps.backdrop]`,
//!   `[maps.backdrop]`), and the repeatable `--backdrop KEY=VALUE`, which wins
//!   key by key. Unknown keys are refused. A `[backdrop]` table (or a
//!   `--backdrop`) with the effective `render_target` left at `tiles` is an
//!   error that names the fix.
//! - `[[maps.districts]]`, `split = "auto:N"` and `district_margin_hexes` in
//!   a layer's `[[maps]]` entry (they are slice keys, so a slice file may
//!   carry them too). They have no command-line form, and an interior made
//!   from an exterior does not take them.
//!
//! [`crate::Inputs::render_target`], [`crate::Inputs::backdrop`] and
//! [`crate::Inputs::districts`] give a run's (or, through `Inputs::for_map`,
//! one map's) effective values.
//!
//! **Defaults are today's behaviour.** With nothing set the map stage's key
//! is the one it had before this module existed: the slice's Target B keys
//! are left out of the hashed slice text and [`key_text`] is hashed only
//! when the target is `backdrop` or the map has districts.
//!
//! **Decisions** (the brief left these open):
//!
//! - District map stems follow the `map` key's rule (1 to 8 of lowercase
//!   letters, digits, `_`, `-`), are unique in the layer, and may not be the
//!   stem of another map of the layer; a district may reuse its own parent
//!   map's stem (the first district keeping the parent's name).
//! - Two to eight districts per map. Each district carries a polygon (at
//!   least three finite points, not degenerate), or none does and
//!   `split = "auto:N"` finds the cuts; mixing the two is refused, as is
//!   `split` with N different from the number of districts.
//! - `ceiling_cut_z`: a number above 0 (source units, at most 5,000), or
//!   `0` or `"off"` for no cut. On the command line `ceiling_cut_z=off`
//!   needs no quotes.

use std::collections::BTreeSet;
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{ConvertError, Inputs, SliceSpec};

/// Chunk sizes the backdrop writer accepts, in pixels.
pub const CHUNK_SIZES: [u32; 4] = [64, 128, 256, 512];
/// Defaults of the `[backdrop]` table.
pub const DEFAULT_CHUNK_SIZE: u32 = 256;
pub const DEFAULT_CEILING_CUT_Z: f64 = 180.0;
pub const DEFAULT_FADE_KERB_Z: f64 = 60.0;
pub const DEFAULT_LOWER_LEVEL_DIM: f64 = 0.55;
pub const DEFAULT_LOWER_LEVEL_DESATURATE: f64 = 0.25;
pub const DEFAULT_LOWER_LEVEL_CONTRAST: f64 = 0.0;
pub const DEFAULT_LOWER_LEVEL_CEILING: f64 = 1.0;
pub const DEFAULT_LOWER_LEVEL_COOL: f64 = 0.0;
/// The backdrop profile's legibility lighting (`foundry_render::Lighting`),
/// tuned by eye on the real Megaton and Super-Duper Mart: the shadows of
/// rust and sheet metal lifted and the floor calmed a little against what
/// stands on it.
pub const DEFAULT_AMBIENT_LIFT: f64 = 0.35;
pub const DEFAULT_SHADOW_FLOOR: f64 = 0.2;
pub const DEFAULT_FLOOR_CALM: f64 = 0.15;
/// The lower-level tone of an interior's storey below (the profile's
/// interior keys): greyed more, a ceiling on its lightness, contrast taken
/// out, a cool shift, so that the storey the player stands on reads first.
pub const INTERIOR_LOWER_LEVEL_DESATURATE: f64 = 0.35;
pub const INTERIOR_LOWER_LEVEL_CEILING: f64 = 0.5;
pub const INTERIOR_LOWER_LEVEL_CONTRAST: f64 = 0.1;
pub const INTERIOR_LOWER_LEVEL_COOL: f64 = 0.3;
/// Defaults of the floor-plate keys: `foundry_render::Floorplate`'s own.
pub const DEFAULT_EDGE_STRENGTH: f64 = 0.32;
pub const DEFAULT_EDGE_WIDTH_PX: u32 = 6;
pub const DEFAULT_THRESHOLD_STRENGTH: f64 = 0.22;
/// Defaults of the structural filter (`map_slicer::StructureFilter`'s own,
/// kept on the real Megaton, Super-Duper Mart and Rivet City builds): a
/// walker passes under 220 units; a support is at least 3 times as tall
/// as its foot is wide, with a foot of at most 150 by 150 units.
pub const DEFAULT_DOORWAY_Z: f64 = 220.0;
pub const DEFAULT_STILT_MIN_SLENDERNESS: f64 = 3.0;
pub const DEFAULT_STILT_MAX_BASE_AREA: f64 = 22_500.0;
pub const DEFAULT_UNDER_FLOOR_TILE_CAP: u32 = 3000;
/// Widest floor-plate edge, in pixels.
pub const MAX_EDGE_WIDTH_PX: u32 = 16;
/// Largest `under_floor_tile_cap`: the tile list's addressable rows.
pub const MAX_UNDER_FLOOR_TILE_CAP: u32 = 16_383;
/// Defaults of the `[routes]` table.
pub const DEFAULT_WIDEN_HEXES: u32 = 1;
pub const DEFAULT_MAX_CROSSINGS: u32 = 8;
pub const DEFAULT_MIN_CROSSING_SPACING_HEXES: u32 = 12;
pub const DEFAULT_DEAD_END_MAX_HEXES: u32 = 24;
pub const DEFAULT_DEAD_END_NECK_HEXES: u32 = 2;
pub const DEFAULT_ROUTE_FLOOR_LIFT: f64 = 0.10;
pub const DEFAULT_OFF_ROUTE_CALM: f64 = 0.05;
pub const DEFAULT_CLEARANCE_CUT_Z: f64 = 150.0;
/// Default of `district_margin_hexes`.
pub const DEFAULT_DISTRICT_MARGIN_HEXES: u32 = 8;
/// Most districts one map may be split into.
pub const MAX_DISTRICTS: usize = 8;

// --- Lenient numbers ---------------------------------------------------------

/// A number written as an integer or a float (`180` or `180.0`).
struct NumVisitor;

impl Visitor<'_> for NumVisitor {
    type Value = f64;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a number")
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<f64, E> {
        Ok(v)
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<f64, E> {
        Ok(v as f64)
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<f64, E> {
        Ok(v as f64)
    }
}

struct Num(f64);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(NumVisitor).map(Num)
    }
}

fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Num::deserialize(d).map(|n| Some(n.0))
}

fn point<E: de::Error>(coords: Vec<Num>) -> Result<[f64; 2], E> {
    match coords.as_slice() {
        [x, y] => Ok([x.0, y.0]),
        other => Err(E::custom(format!(
            "a point is [x, y]: {} numbers given",
            other.len()
        ))),
    }
}

fn lenient_point<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[f64; 2]>, D::Error> {
    point(Vec::<Num>::deserialize(d)?).map(Some)
}

fn lenient_points<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<[f64; 2]>>, D::Error> {
    Vec::<Vec<Num>>::deserialize(d)?
        .into_iter()
        .map(point)
        .collect::<Result<_, _>>()
        .map(Some)
}

// --- render_target -------------------------------------------------------------

/// How a map's static architecture is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderTarget {
    /// Target A: floor tiles, wall strips, scenery objects. Today's maps.
    #[default]
    Tiles,
    /// Target B: one painted backdrop per elevation.
    Backdrop,
}

impl RenderTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            RenderTarget::Tiles => "tiles",
            RenderTarget::Backdrop => "backdrop",
        }
    }
}

impl std::str::FromStr for RenderTarget {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text.trim() {
            "tiles" => Ok(RenderTarget::Tiles),
            "backdrop" => Ok(RenderTarget::Backdrop),
            other => Err(format!(
                "render_target = {other:?}: expected \"tiles\" or \"backdrop\""
            )),
        }
    }
}

// --- [backdrop] ----------------------------------------------------------------

/// `ceiling_cut_z`: a height, or off (`0` or `"off"`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CeilingCut {
    Off,
    Z(f64),
}

impl Serialize for CeilingCut {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            CeilingCut::Off => s.serialize_str("off"),
            CeilingCut::Z(z) => s.serialize_f64(*z),
        }
    }
}

/// Reads a height, `0` or `"off"`, naming `key` in its error.
struct CutVisitor(&'static str);

impl Visitor<'_> for CutVisitor {
    type Value = CeilingCut;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a height in source units, 0, or \"off\"")
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<CeilingCut, E> {
        Ok(if v == 0.0 {
            CeilingCut::Off
        } else {
            CeilingCut::Z(v)
        })
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<CeilingCut, E> {
        self.visit_f64(v as f64)
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<CeilingCut, E> {
        self.visit_f64(v as f64)
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<CeilingCut, E> {
        if v.trim().eq_ignore_ascii_case("off") {
            Ok(CeilingCut::Off)
        } else {
            Err(E::custom(format!(
                "{} = {v:?}: expected a height, 0, or \"off\"",
                self.0
            )))
        }
    }
}

impl<'de> Deserialize<'de> for CeilingCut {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(CutVisitor("ceiling_cut_z"))
    }
}

/// `clearance_cut_z` of `[routes]`: the same forms as `ceiling_cut_z`.
fn clearance<'de, D: Deserializer<'de>>(d: D) -> Result<Option<CeilingCut>, D::Error> {
    d.deserialize_any(CutVisitor("clearance_cut_z")).map(Some)
}

/// `[backdrop] floor_mode`: where the painted floor comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloorMode {
    /// The floor the source's meshes paint, as built (today's).
    #[default]
    AsBuilt,
    /// A flat floor plate over the navmesh's walkable surface.
    NavmeshFlat,
}

impl FloorMode {
    pub fn as_str(self) -> &'static str {
        match self {
            FloorMode::AsBuilt => "as_built",
            FloorMode::NavmeshFlat => "navmesh_flat",
        }
    }
}

/// `[backdrop.floorplate]` as written (the same keys may stand in
/// `[backdrop]` itself; one key set in both is refused).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorplateSpec {
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub edge_strength: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_width_px: Option<u32>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub threshold_strength: Option<f64>,
}

impl FloorplateSpec {
    /// `self` with every key `over` sets replaced by `over`'s.
    pub fn over(&self, over: &FloorplateSpec) -> FloorplateSpec {
        FloorplateSpec {
            edge_strength: over.edge_strength.or(self.edge_strength),
            edge_width_px: over.edge_width_px.or(self.edge_width_px),
            threshold_strength: over.threshold_strength.or(self.threshold_strength),
        }
    }
}

/// The `[backdrop]` table as written: every key optional, so tables laid
/// over one another merge key by key ([`BackdropSpec::over`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackdropSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_cut_z: Option<CeilingCut>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub fade_kerb_z: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lower_level_dim: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lower_level_desaturate: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub ambient_lift: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub shadow_floor: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub floor_calm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_descriptions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extended_art: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_floor: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_floor_cut: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lower_level_contrast: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lower_level_ceiling: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lower_level_cool: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_mode: Option<FloorMode>,
    /// `[backdrop.floorplate]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floorplate: Option<FloorplateSpec>,
    /// The floor-plate keys written in `[backdrop]` itself.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub edge_strength: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_width_px: Option<u32>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub threshold_strength: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure_filter: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub doorway_z: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub stilt_min_slenderness: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub stilt_max_base_area: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_floor_tile_cap: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underfloor_plane: Option<bool>,
}

impl BackdropSpec {
    /// `self` with every key `over` sets replaced by `over`'s.
    pub fn over(&self, over: &BackdropSpec) -> BackdropSpec {
        BackdropSpec {
            chunk_size: over.chunk_size.or(self.chunk_size),
            ceiling_cut_z: over.ceiling_cut_z.or(self.ceiling_cut_z),
            fade: over.fade.or(self.fade),
            fade_kerb_z: over.fade_kerb_z.or(self.fade_kerb_z),
            lower_level_dim: over.lower_level_dim.or(self.lower_level_dim),
            lower_level_desaturate: over.lower_level_desaturate.or(self.lower_level_desaturate),
            ambient_lift: over.ambient_lift.or(self.ambient_lift),
            shadow_floor: over.shadow_floor.or(self.shadow_floor),
            floor_calm: over.floor_calm.or(self.floor_calm),
            clean_descriptions: over.clean_descriptions.or(self.clean_descriptions),
            extended_art: over.extended_art.or(self.extended_art),
            under_floor: over.under_floor.or(self.under_floor),
            local_floor_cut: over.local_floor_cut.or(self.local_floor_cut),
            lower_level_contrast: over.lower_level_contrast.or(self.lower_level_contrast),
            lower_level_ceiling: over.lower_level_ceiling.or(self.lower_level_ceiling),
            lower_level_cool: over.lower_level_cool.or(self.lower_level_cool),
            floor_mode: over.floor_mode.or(self.floor_mode),
            floorplate: match (self.floorplate, over.floorplate) {
                (Some(a), Some(b)) => Some(a.over(&b)),
                (a, b) => b.or(a),
            },
            edge_strength: over.edge_strength.or(self.edge_strength),
            edge_width_px: over.edge_width_px.or(self.edge_width_px),
            threshold_strength: over.threshold_strength.or(self.threshold_strength),
            structure_filter: over.structure_filter.or(self.structure_filter),
            doorway_z: over.doorway_z.or(self.doorway_z),
            stilt_min_slenderness: over.stilt_min_slenderness.or(self.stilt_min_slenderness),
            stilt_max_base_area: over.stilt_max_base_area.or(self.stilt_max_base_area),
            under_floor_tile_cap: over.under_floor_tile_cap.or(self.under_floor_tile_cap),
            underfloor_plane: over.underfloor_plane.or(self.underfloor_plane),
        }
    }

    /// The floor-plate keys, from `[backdrop.floorplate]` and `[backdrop]`
    /// together; a key set in both is refused.
    fn floorplate_keys(&self) -> Result<FloorplateSpec, String> {
        let table = self.floorplate.unwrap_or_default();
        let both = |key: &str| {
            Err(format!(
                "[backdrop] {key} is set both in [backdrop] and in [backdrop.floorplate]: keep one"
            ))
        };
        if table.edge_strength.is_some() && self.edge_strength.is_some() {
            return both("edge_strength");
        }
        if table.edge_width_px.is_some() && self.edge_width_px.is_some() {
            return both("edge_width_px");
        }
        if table.threshold_strength.is_some() && self.threshold_strength.is_some() {
            return both("threshold_strength");
        }
        Ok(FloorplateSpec {
            edge_strength: table.edge_strength.or(self.edge_strength),
            edge_width_px: table.edge_width_px.or(self.edge_width_px),
            threshold_strength: table.threshold_strength.or(self.threshold_strength),
        })
    }

    /// Whether no key is set.
    pub fn is_empty(&self) -> bool {
        *self == BackdropSpec::default()
    }

    /// One `--backdrop KEY=VALUE` argument: the value is read as TOML
    /// (`128`, `0.4`, `false`, `"off"`); a bare word that is not TOML
    /// (`ceiling_cut_z=off`) is read as a string.
    pub fn parse_assignment(text: &str) -> Result<BackdropSpec, String> {
        let Some((key, value)) = text.split_once('=') else {
            return Err(format!("--backdrop {text}: expected KEY=VALUE"));
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty()
            || key.starts_with('.')
            || key.ends_with('.')
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.')
        {
            return Err(format!("--backdrop {text}: {key:?} is not a key"));
        }
        if value.is_empty() {
            return Err(format!("--backdrop {text}: expected KEY=VALUE"));
        }
        match toml::from_str::<BackdropSpec>(&format!("{key} = {value}")) {
            Ok(spec) => Ok(spec),
            Err(first) => {
                let quoted = format!("{key} = \"{}\"", value.replace('"', ""));
                toml::from_str::<BackdropSpec>(&quoted)
                    .map_err(|_| format!("--backdrop {text}: {}", first.message()))
            }
        }
    }
}

/// The effective `[backdrop]` settings of one map. Field names are the
/// table's keys.
#[derive(Clone, PartialEq, Serialize)]
pub struct Backdrop {
    /// Side of one `.bkc` chunk in pixels: 64, 128, 256 or 512.
    pub chunk_size: u32,
    /// Source units above the storey floor; geometry above is clipped.
    /// `None`: no cut (`0` or `"off"`).
    pub ceiling_cut_z: Option<f64>,
    /// Upright geometry taller than `fade_kerb_z` over or near walkable
    /// ground fades when it hides a walker.
    pub fade: bool,
    pub fade_kerb_z: f64,
    /// Elevation below shown as floor context at this brightness, and how
    /// much colour it loses (0 to 1).
    pub lower_level_dim: f64,
    pub lower_level_desaturate: f64,
    /// Lighting of the painted image (`foundry_render::Lighting`), 0 to 1.
    pub ambient_lift: f64,
    pub shadow_floor: f64,
    pub floor_calm: f64,
    /// Under a backdrop, the readable descriptions (no source-engine
    /// names) and the extended art identifiers are on by default.
    pub clean_descriptions: bool,
    pub extended_art: bool,
    /// Floor tiles are painted under faded paint, so a fading wall shows
    /// ground and not the void.
    pub under_floor: bool,
    /// The ceiling cut is measured from the local walkable surface, not
    /// the storey's floor.
    pub local_floor_cut: bool,
    /// The dimmed lower-level context on a bright interior: contrast
    /// (0 to 1, 0 = none) and a ceiling on its brightness (0 to 1, 1 =
    /// off). Plain numbers, read by the renderer.
    pub lower_level_contrast: f64,
    pub lower_level_ceiling: f64,
    /// A cool (blue) shift of the lower-level context, 0 to 1 (0 = none).
    pub lower_level_cool: f64,
    /// Where the painted floor comes from (`as_built` or `navmesh_flat`).
    pub floor_mode: FloorMode,
    /// The floor plate's edges and thresholds.
    pub floorplate: Floorplate,
    /// The structure filter: doorways and stilts.
    pub structure: StructureFilter,
    /// Most under-floor tiles a map may draw.
    pub under_floor_tile_cap: u32,
    /// The under-floor plane in the backdrop file itself (plane bit 3,
    /// read by the engine since Engine Wave 2A.5). On by default; with it
    /// no fallback floor tiles are cut ([`Backdrop::fade_floor_tiles`]).
    pub underfloor_plane: bool,
}

/// `[backdrop.floorplate]`, effective.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Floorplate {
    /// How dark the plate's edge is drawn, 0 to 1.
    pub edge_strength: f64,
    /// The edge's width in pixels, 1 to [`MAX_EDGE_WIDTH_PX`].
    pub edge_width_px: u32,
    /// How strongly a threshold (a doorway's floor) is marked, 0 to 1.
    pub threshold_strength: f64,
}

impl Default for Floorplate {
    fn default() -> Self {
        Floorplate {
            edge_strength: DEFAULT_EDGE_STRENGTH,
            edge_width_px: DEFAULT_EDGE_WIDTH_PX,
            threshold_strength: DEFAULT_THRESHOLD_STRENGTH,
        }
    }
}

/// `structure_filter` and its keys, effective. The keys are read only
/// with the filter on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct StructureFilter {
    pub on: bool,
    /// Source units above the floor below which an opening counts as a
    /// doorway.
    pub doorway_z: f64,
    /// Height over base width at which an upright piece counts as a
    /// stilt.
    pub stilt_min_slenderness: f64,
    /// The largest footprint a stilt may have, source units squared.
    pub stilt_max_base_area: f64,
}

impl Default for StructureFilter {
    fn default() -> Self {
        StructureFilter {
            on: true,
            doorway_z: DEFAULT_DOORWAY_Z,
            stilt_min_slenderness: DEFAULT_STILT_MIN_SLENDERNESS,
            stilt_max_base_area: DEFAULT_STILT_MAX_BASE_AREA,
        }
    }
}

/// What the map stage's key hashes: the fields of the first pass in their
/// own format, then each later key only when it is not at its default, so
/// that a table that leaves them alone hashes as it did.
impl fmt::Debug for Backdrop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = Backdrop::default();
        let mut s = f.debug_struct("Backdrop");
        s.field("chunk_size", &self.chunk_size)
            .field("ceiling_cut_z", &self.ceiling_cut_z)
            .field("fade", &self.fade)
            .field("fade_kerb_z", &self.fade_kerb_z)
            .field("lower_level_dim", &self.lower_level_dim)
            .field("lower_level_desaturate", &self.lower_level_desaturate)
            .field("ambient_lift", &self.ambient_lift)
            .field("shadow_floor", &self.shadow_floor)
            .field("floor_calm", &self.floor_calm)
            .field("clean_descriptions", &self.clean_descriptions)
            .field("extended_art", &self.extended_art);
        if self.under_floor != d.under_floor {
            s.field("under_floor", &self.under_floor);
        }
        if self.local_floor_cut != d.local_floor_cut {
            s.field("local_floor_cut", &self.local_floor_cut);
        }
        if self.lower_level_contrast != d.lower_level_contrast {
            s.field("lower_level_contrast", &self.lower_level_contrast);
        }
        if self.lower_level_ceiling != d.lower_level_ceiling {
            s.field("lower_level_ceiling", &self.lower_level_ceiling);
        }
        if self.lower_level_cool != d.lower_level_cool {
            s.field("lower_level_cool", &self.lower_level_cool);
        }
        if self.floor_mode != d.floor_mode {
            s.field("floor_mode", &self.floor_mode);
        }
        if self.floorplate != d.floorplate {
            s.field("floorplate", &self.floorplate);
        }
        if self.structure != d.structure {
            s.field("structure", &self.structure);
        }
        if self.under_floor_tile_cap != d.under_floor_tile_cap {
            s.field("under_floor_tile_cap", &self.under_floor_tile_cap);
        }
        if self.underfloor_plane != d.underfloor_plane {
            s.field("underfloor_plane", &self.underfloor_plane);
        }
        s.finish()
    }
}

impl Default for Backdrop {
    fn default() -> Self {
        Backdrop {
            chunk_size: DEFAULT_CHUNK_SIZE,
            ceiling_cut_z: Some(DEFAULT_CEILING_CUT_Z),
            fade: true,
            fade_kerb_z: DEFAULT_FADE_KERB_Z,
            lower_level_dim: DEFAULT_LOWER_LEVEL_DIM,
            lower_level_desaturate: DEFAULT_LOWER_LEVEL_DESATURATE,
            ambient_lift: DEFAULT_AMBIENT_LIFT,
            shadow_floor: DEFAULT_SHADOW_FLOOR,
            floor_calm: DEFAULT_FLOOR_CALM,
            clean_descriptions: true,
            extended_art: true,
            under_floor: true,
            local_floor_cut: true,
            lower_level_contrast: DEFAULT_LOWER_LEVEL_CONTRAST,
            lower_level_ceiling: DEFAULT_LOWER_LEVEL_CEILING,
            lower_level_cool: DEFAULT_LOWER_LEVEL_COOL,
            floor_mode: FloorMode::NavmeshFlat,
            floorplate: Floorplate::default(),
            structure: StructureFilter::default(),
            under_floor_tile_cap: DEFAULT_UNDER_FLOOR_TILE_CAP,
            underfloor_plane: true,
        }
    }
}

impl Backdrop {
    /// Whether fallback floor tiles are cut under faded paint: `under_floor`
    /// on and the under-floor plane not written (`underfloor_plane =
    /// false`); with the plane the engine shows the floor itself.
    pub fn fade_floor_tiles(&self) -> bool {
        self.under_floor && !self.underfloor_plane
    }

    /// The defaults with the table's keys laid over them, validated.
    pub fn from_spec(spec: &BackdropSpec) -> Result<Self, String> {
        Self::from_spec_for(spec, false)
    }

    /// The backdrop profile of an exterior ([`Backdrop::default`]) or an
    /// interior ([`Backdrop::interior`]).
    pub fn profile(interior: bool) -> Backdrop {
        if interior {
            Backdrop::interior()
        } else {
            Backdrop::default()
        }
    }

    /// The profile of an interior: the exterior's with the interior
    /// lower-level tone.
    pub fn interior() -> Backdrop {
        Backdrop {
            lower_level_desaturate: INTERIOR_LOWER_LEVEL_DESATURATE,
            lower_level_ceiling: INTERIOR_LOWER_LEVEL_CEILING,
            lower_level_contrast: INTERIOR_LOWER_LEVEL_CONTRAST,
            lower_level_cool: INTERIOR_LOWER_LEVEL_COOL,
            ..Backdrop::default()
        }
    }

    /// [`Backdrop::from_spec`] over the profile of an interior or an
    /// exterior ([`Backdrop::profile`]).
    pub fn from_spec_for(spec: &BackdropSpec, interior: bool) -> Result<Self, String> {
        let d = Backdrop::profile(interior);
        let b = Backdrop {
            chunk_size: spec.chunk_size.unwrap_or(d.chunk_size),
            ceiling_cut_z: match spec.ceiling_cut_z {
                None => d.ceiling_cut_z,
                Some(CeilingCut::Off) => None,
                Some(CeilingCut::Z(z)) => Some(z),
            },
            fade: spec.fade.unwrap_or(d.fade),
            fade_kerb_z: spec.fade_kerb_z.unwrap_or(d.fade_kerb_z),
            lower_level_dim: spec.lower_level_dim.unwrap_or(d.lower_level_dim),
            lower_level_desaturate: spec
                .lower_level_desaturate
                .unwrap_or(d.lower_level_desaturate),
            ambient_lift: spec.ambient_lift.unwrap_or(d.ambient_lift),
            shadow_floor: spec.shadow_floor.unwrap_or(d.shadow_floor),
            floor_calm: spec.floor_calm.unwrap_or(d.floor_calm),
            clean_descriptions: spec.clean_descriptions.unwrap_or(d.clean_descriptions),
            extended_art: spec.extended_art.unwrap_or(d.extended_art),
            under_floor: spec.under_floor.unwrap_or(d.under_floor),
            local_floor_cut: spec.local_floor_cut.unwrap_or(d.local_floor_cut),
            lower_level_contrast: spec.lower_level_contrast.unwrap_or(d.lower_level_contrast),
            lower_level_ceiling: spec.lower_level_ceiling.unwrap_or(d.lower_level_ceiling),
            lower_level_cool: spec.lower_level_cool.unwrap_or(d.lower_level_cool),
            floor_mode: spec.floor_mode.unwrap_or(d.floor_mode),
            floorplate: {
                let keys = spec.floorplate_keys()?;
                Floorplate {
                    edge_strength: keys.edge_strength.unwrap_or(d.floorplate.edge_strength),
                    edge_width_px: keys.edge_width_px.unwrap_or(d.floorplate.edge_width_px),
                    threshold_strength: keys
                        .threshold_strength
                        .unwrap_or(d.floorplate.threshold_strength),
                }
            },
            structure: StructureFilter {
                on: spec.structure_filter.unwrap_or(d.structure.on),
                doorway_z: spec.doorway_z.unwrap_or(d.structure.doorway_z),
                stilt_min_slenderness: spec
                    .stilt_min_slenderness
                    .unwrap_or(d.structure.stilt_min_slenderness),
                stilt_max_base_area: spec
                    .stilt_max_base_area
                    .unwrap_or(d.structure.stilt_max_base_area),
            },
            under_floor_tile_cap: spec.under_floor_tile_cap.unwrap_or(d.under_floor_tile_cap),
            underfloor_plane: spec.underfloor_plane.unwrap_or(d.underfloor_plane),
        };
        b.validate()?;
        Ok(b)
    }

    /// Checks every value against its range.
    pub fn validate(&self) -> Result<(), String> {
        let bad = |key: &str, value: f64, range: &str| {
            Err(format!("[backdrop] {key} = {value}: expected {range}"))
        };
        if !CHUNK_SIZES.contains(&self.chunk_size) {
            return Err(format!(
                "[backdrop] chunk_size = {}: expected 64, 128, 256 or 512",
                self.chunk_size
            ));
        }
        if let Some(z) = self.ceiling_cut_z
            && !(z.is_finite() && z > 0.0 && z <= 5_000.0)
        {
            return bad(
                "ceiling_cut_z",
                z,
                "a height above 0 and at most 5000 source units, or 0 or \"off\" for no cut",
            );
        }
        if !(self.fade_kerb_z.is_finite() && (0.0..=2_000.0).contains(&self.fade_kerb_z)) {
            return bad("fade_kerb_z", self.fade_kerb_z, "0 to 2000 source units");
        }
        for (key, value) in [
            ("lower_level_dim", self.lower_level_dim),
            ("lower_level_desaturate", self.lower_level_desaturate),
            ("ambient_lift", self.ambient_lift),
            ("shadow_floor", self.shadow_floor),
            ("floor_calm", self.floor_calm),
            ("lower_level_contrast", self.lower_level_contrast),
            ("lower_level_ceiling", self.lower_level_ceiling),
            ("lower_level_cool", self.lower_level_cool),
        ] {
            if !(value.is_finite() && (0.0..=1.0).contains(&value)) {
                return bad(key, value, "0 to 1");
            }
        }
        if self.lower_level_ceiling <= 0.0 {
            return bad(
                "lower_level_ceiling",
                self.lower_level_ceiling,
                "above 0 and at most 1 (1 = off)",
            );
        }
        let plate = self.floorplate;
        for (key, value) in [
            ("edge_strength", plate.edge_strength),
            ("threshold_strength", plate.threshold_strength),
        ] {
            if !(value.is_finite() && (0.0..=1.0).contains(&value)) {
                return bad(key, value, "0 to 1");
            }
        }
        if !(1..=MAX_EDGE_WIDTH_PX).contains(&plate.edge_width_px) {
            return Err(format!(
                "[backdrop] edge_width_px = {}: expected 1 to {MAX_EDGE_WIDTH_PX} pixels",
                plate.edge_width_px
            ));
        }
        let st = self.structure;
        if !(st.doorway_z.is_finite() && st.doorway_z > 0.0 && st.doorway_z <= 2_000.0) {
            return bad(
                "doorway_z",
                st.doorway_z,
                "above 0 and at most 2000 source units",
            );
        }
        if !(st.stilt_min_slenderness.is_finite()
            && (1.0..=100.0).contains(&st.stilt_min_slenderness))
        {
            return bad(
                "stilt_min_slenderness",
                st.stilt_min_slenderness,
                "1 to 100 (height over base width)",
            );
        }
        if !(st.stilt_max_base_area.is_finite()
            && st.stilt_max_base_area > 0.0
            && st.stilt_max_base_area <= 1_000_000.0)
        {
            return bad(
                "stilt_max_base_area",
                st.stilt_max_base_area,
                "above 0 and at most 1000000 source units squared",
            );
        }
        if self.under_floor_tile_cap > MAX_UNDER_FLOOR_TILE_CAP {
            return Err(format!(
                "[backdrop] under_floor_tile_cap = {}: expected 0 to {MAX_UNDER_FLOOR_TILE_CAP} tiles",
                self.under_floor_tile_cap
            ));
        }
        Ok(())
    }

    /// Whether every field is at its default.
    pub fn is_default(&self) -> bool {
        *self == Backdrop::default()
    }

    /// The report's lines (`## Target B`), for the pipeline stage that
    /// reports it.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "backdrop: chunk_size {}, ceiling_cut_z {}, fade {} (kerb {} units)",
                self.chunk_size,
                self.ceiling_cut_z
                    .map_or_else(|| "off".to_owned(), |z| z.to_string()),
                self.fade,
                self.fade_kerb_z
            ),
            format!(
                "backdrop: lower_level_dim {}, lower_level_desaturate {}, ambient_lift {}, shadow_floor {}, floor_calm {}, clean_descriptions {}, extended_art {}",
                self.lower_level_dim,
                self.lower_level_desaturate,
                self.ambient_lift,
                self.shadow_floor,
                self.floor_calm,
                self.clean_descriptions,
                self.extended_art
            ),
            format!(
                "backdrop: under_floor {}, local_floor_cut {}, lower_level_contrast {}, lower_level_ceiling {}, lower_level_cool {}",
                self.under_floor,
                self.local_floor_cut,
                self.lower_level_contrast,
                self.lower_level_ceiling,
                self.lower_level_cool
            ),
        ];
        {
            lines.push(format!(
                "backdrop: floor_mode {}, floorplate edge_strength {} edge_width_px {} threshold_strength {}, \
                 structure_filter {} (doorway_z {}, stilt_min_slenderness {}, stilt_max_base_area {}), \
                 under_floor_tile_cap {}, underfloor_plane {}",
                self.floor_mode.as_str(),
                self.floorplate.edge_strength,
                self.floorplate.edge_width_px,
                self.floorplate.threshold_strength,
                self.structure.on,
                self.structure.doorway_z,
                self.structure.stilt_min_slenderness,
                self.structure.stilt_max_base_area,
                self.under_floor_tile_cap,
                self.underfloor_plane
            ));
        }
        lines
    }
}

// --- [routes] --------------------------------------------------------------------

/// The `[routes]` table as written: every key optional, so tables laid over
/// one another merge key by key ([`RoutesSpec::over`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutesSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coherent_routes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widen_hexes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_crossings: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_crossing_spacing_hexes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune_dead_ends: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_end_max_hexes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_end_neck_hexes: Option<u32>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub route_floor_lift: Option<f64>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub off_route_calm: Option<f64>,
    #[serde(
        default,
        deserialize_with = "clearance",
        skip_serializing_if = "Option::is_none"
    )]
    pub clearance_cut_z: Option<CeilingCut>,
}

impl RoutesSpec {
    /// `self` with every key `over` sets replaced by `over`'s.
    pub fn over(&self, over: &RoutesSpec) -> RoutesSpec {
        RoutesSpec {
            coherent_routes: over.coherent_routes.or(self.coherent_routes),
            widen_hexes: over.widen_hexes.or(self.widen_hexes),
            max_crossings: over.max_crossings.or(self.max_crossings),
            min_crossing_spacing_hexes: over
                .min_crossing_spacing_hexes
                .or(self.min_crossing_spacing_hexes),
            prune_dead_ends: over.prune_dead_ends.or(self.prune_dead_ends),
            dead_end_max_hexes: over.dead_end_max_hexes.or(self.dead_end_max_hexes),
            dead_end_neck_hexes: over.dead_end_neck_hexes.or(self.dead_end_neck_hexes),
            route_floor_lift: over.route_floor_lift.or(self.route_floor_lift),
            off_route_calm: over.off_route_calm.or(self.off_route_calm),
            clearance_cut_z: over.clearance_cut_z.or(self.clearance_cut_z),
        }
    }

    /// Whether no key is set.
    pub fn is_empty(&self) -> bool {
        *self == RoutesSpec::default()
    }

    /// One `--routes KEY=VALUE` argument, read as `--backdrop` is (TOML,
    /// else a bare word as a string). The command line does not take it yet
    /// (no `Inputs` field); the wiring may.
    pub fn parse_assignment(text: &str) -> Result<RoutesSpec, String> {
        let Some((key, value)) = text.split_once('=') else {
            return Err(format!("--routes {text}: expected KEY=VALUE"));
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return Err(format!("--routes {text}: {key:?} is not a key"));
        }
        if value.is_empty() {
            return Err(format!("--routes {text}: expected KEY=VALUE"));
        }
        match toml::from_str::<RoutesSpec>(&format!("{key} = {value}")) {
            Ok(spec) => Ok(spec),
            Err(first) => {
                let quoted = format!("{key} = \"{}\"", value.replace('"', ""));
                toml::from_str::<RoutesSpec>(&quoted)
                    .map_err(|_| format!("--routes {text}: {}", first.message()))
            }
        }
    }
}

/// The effective `[routes]` settings of one map: a coherent network of
/// routes (destinations joined by widened, dead-end-pruned, crossing-capped
/// paths), tinted on the backdrop. Field names are the table's keys. With
/// `coherent_routes` false every other key is inert.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Routes {
    pub coherent_routes: bool,
    /// Hexes added each side of a route (0 to 3).
    pub widen_hexes: u32,
    /// Most places a route may cross another (1 to 64).
    pub max_crossings: u32,
    /// Fewest hexes between two crossings (0 to 200).
    pub min_crossing_spacing_hexes: u32,
    /// Closed-off dead ends are filled in.
    pub prune_dead_ends: bool,
    /// A dead end of at most this many hexes (0 to 1000) is pruned...
    pub dead_end_max_hexes: u32,
    /// ... when its neck is at most this many hexes wide (0 to 16).
    pub dead_end_neck_hexes: u32,
    /// Backdrop tint: a lift on route floor, a calm off it (0 to 0.3).
    pub route_floor_lift: f64,
    pub off_route_calm: f64,
    /// Geometry more than this many source units above the route's
    /// surface is cut where it would stand over a route. `None`: off.
    pub clearance_cut_z: Option<f64>,
}

impl Default for Routes {
    fn default() -> Self {
        Routes {
            coherent_routes: false,
            widen_hexes: DEFAULT_WIDEN_HEXES,
            max_crossings: DEFAULT_MAX_CROSSINGS,
            min_crossing_spacing_hexes: DEFAULT_MIN_CROSSING_SPACING_HEXES,
            prune_dead_ends: true,
            dead_end_max_hexes: DEFAULT_DEAD_END_MAX_HEXES,
            dead_end_neck_hexes: DEFAULT_DEAD_END_NECK_HEXES,
            route_floor_lift: DEFAULT_ROUTE_FLOOR_LIFT,
            off_route_calm: DEFAULT_OFF_ROUTE_CALM,
            clearance_cut_z: Some(DEFAULT_CLEARANCE_CUT_Z),
        }
    }
}

impl Routes {
    /// The defaults with the table's keys laid over them, validated.
    pub fn from_spec(spec: &RoutesSpec) -> Result<Self, String> {
        Self::from_spec_for(spec, false)
    }

    /// [`Routes::from_spec`] with `coherent_routes` defaulting to `on`
    /// (the backdrop profile's default).
    pub fn from_spec_for(spec: &RoutesSpec, on: bool) -> Result<Self, String> {
        let d = Routes::default();
        let r = Routes {
            coherent_routes: spec.coherent_routes.unwrap_or(on),
            widen_hexes: spec.widen_hexes.unwrap_or(d.widen_hexes),
            max_crossings: spec.max_crossings.unwrap_or(d.max_crossings),
            min_crossing_spacing_hexes: spec
                .min_crossing_spacing_hexes
                .unwrap_or(d.min_crossing_spacing_hexes),
            prune_dead_ends: spec.prune_dead_ends.unwrap_or(d.prune_dead_ends),
            dead_end_max_hexes: spec.dead_end_max_hexes.unwrap_or(d.dead_end_max_hexes),
            dead_end_neck_hexes: spec.dead_end_neck_hexes.unwrap_or(d.dead_end_neck_hexes),
            route_floor_lift: spec.route_floor_lift.unwrap_or(d.route_floor_lift),
            off_route_calm: spec.off_route_calm.unwrap_or(d.off_route_calm),
            clearance_cut_z: match spec.clearance_cut_z {
                None => d.clearance_cut_z,
                Some(CeilingCut::Off) => None,
                Some(CeilingCut::Z(z)) => Some(z),
            },
        };
        r.validate()?;
        Ok(r)
    }

    /// Checks every value against its range (whether or not the routes are
    /// on: a bad key is refused either way).
    pub fn validate(&self) -> Result<(), String> {
        let int = |key: &str, value: u32, lo: u32, hi: u32| {
            if (lo..=hi).contains(&value) {
                Ok(())
            } else {
                Err(format!("[routes] {key} = {value}: expected {lo} to {hi}"))
            }
        };
        int("widen_hexes", self.widen_hexes, 0, 3)?;
        int("max_crossings", self.max_crossings, 1, 64)?;
        int(
            "min_crossing_spacing_hexes",
            self.min_crossing_spacing_hexes,
            0,
            200,
        )?;
        int("dead_end_max_hexes", self.dead_end_max_hexes, 0, 1_000)?;
        int("dead_end_neck_hexes", self.dead_end_neck_hexes, 0, 16)?;
        for (key, value) in [
            ("route_floor_lift", self.route_floor_lift),
            ("off_route_calm", self.off_route_calm),
        ] {
            if !(value.is_finite() && (0.0..=0.3).contains(&value)) {
                return Err(format!("[routes] {key} = {value}: expected 0 to 0.3"));
            }
        }
        if let Some(z) = self.clearance_cut_z
            && !(z.is_finite() && z > 0.0 && z <= 5_000.0)
        {
            return Err(format!(
                "[routes] clearance_cut_z = {z}: expected a height above 0 and at most 5000 source units, or 0 or \"off\" for no cut"
            ));
        }
        Ok(())
    }

    /// Whether every field is at its default (routes off).
    pub fn is_default(&self) -> bool {
        *self == Routes::default()
    }

    /// What the map stage's key hashes for the routes: nothing while
    /// `coherent_routes` is false (every other key is inert), else every
    /// effective value.
    pub fn key_text(&self) -> String {
        if self.coherent_routes {
            format!("{self:?}")
        } else {
            String::new()
        }
    }

    /// The report's line, for the pipeline stage that reports it.
    pub fn lines(&self) -> Vec<String> {
        if !self.coherent_routes {
            return vec!["routes: off (coherent_routes false)".to_owned()];
        }
        vec![format!(
            "routes: coherent, widen_hexes {}, max_crossings {}, min_crossing_spacing_hexes {}, \
             prune_dead_ends {}, dead_end_max_hexes {}, dead_end_neck_hexes {}, route_floor_lift {}, \
             off_route_calm {}, clearance_cut_z {}",
            self.widen_hexes,
            self.max_crossings,
            self.min_crossing_spacing_hexes,
            self.prune_dead_ends,
            self.dead_end_max_hexes,
            self.dead_end_neck_hexes,
            self.route_floor_lift,
            self.off_route_calm,
            self.clearance_cut_z
                .map_or_else(|| "off".to_owned(), |z| z.to_string())
        )]
    }
}

// --- districts -------------------------------------------------------------------

/// One `[[maps.districts]]` entry as written.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistrictSpec {
    /// The district's map file stem.
    pub map: String,
    /// The region of the source ground plane the district owns, in source
    /// units before `world_yaw_deg`.
    #[serde(
        default,
        deserialize_with = "lenient_points",
        skip_serializing_if = "Option::is_none"
    )]
    pub polygon: Option<Vec<[f64; 2]>>,
    /// Where the district's entrance is sought, source units.
    #[serde(
        default,
        deserialize_with = "lenient_point",
        skip_serializing_if = "Option::is_none"
    )]
    pub entrance: Option<[f64; 2]>,
}

/// How the districts' regions are found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cuts {
    /// Every district states its polygon.
    Polygons,
    /// `split = "auto:N"`: the pipeline finds N regions.
    Auto(u32),
}

/// The districts of one map, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct Districts {
    pub districts: Vec<DistrictSpec>,
    pub cuts: Cuts,
    /// Hexes of context painted past a district's border, not walkable.
    pub margin_hexes: u32,
}

fn valid_stem(stem: &str) -> bool {
    (1..=8).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn polygon_area(points: &[[f64; 2]]) -> f64 {
    let mut twice = 0.0;
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        twice += a[0] * b[1] - b[0] * a[1];
    }
    twice.abs() / 2.0
}

impl Districts {
    /// The slice's districts, `None` when it sets none. Refuses every
    /// inconsistent combination of the keys.
    pub fn from_slice(slice: &SliceSpec) -> Result<Option<Districts>, String> {
        let Some(list) = &slice.districts else {
            if slice.split.is_some() {
                return Err(
                    "split needs [[maps.districts]] (two or more); remove it or list the districts"
                        .to_owned(),
                );
            }
            if slice.district_margin_hexes.is_some() {
                return Err(
                    "district_margin_hexes needs [[maps.districts]]; remove it or list the districts"
                        .to_owned(),
                );
            }
            return Ok(None);
        };
        if !(2..=MAX_DISTRICTS).contains(&list.len()) {
            return Err(format!(
                "[[maps.districts]]: {} listed, expected 2 to {MAX_DISTRICTS} (a map that is not split has none)",
                list.len()
            ));
        }
        let mut stems = BTreeSet::new();
        for (n, d) in list.iter().enumerate() {
            if !valid_stem(&d.map) {
                return Err(format!(
                    "[[maps.districts]] #{n}: map {:?}: 1 to 8 lowercase letters, digits, '_' or '-'",
                    d.map
                ));
            }
            if !stems.insert(d.map.as_str()) {
                return Err(format!(
                    "[[maps.districts]]: two districts share the map stem {:?}",
                    d.map
                ));
            }
            if let Some(polygon) = &d.polygon {
                if polygon.len() < 3 {
                    return Err(format!(
                        "district {}: polygon has {} points, expected at least 3",
                        d.map,
                        polygon.len()
                    ));
                }
                if polygon.iter().flatten().any(|v| !v.is_finite()) {
                    return Err(format!("district {}: polygon is not finite", d.map));
                }
                if polygon_area(polygon) <= 0.0 {
                    return Err(format!("district {}: polygon encloses no area", d.map));
                }
            }
            if d.entrance.is_some_and(|e| e.iter().any(|v| !v.is_finite())) {
                return Err(format!("district {}: entrance is not finite", d.map));
            }
        }
        let cuts = match &slice.split {
            Some(text) => {
                let Some(n) = text
                    .strip_prefix("auto:")
                    .and_then(|n| n.trim().parse::<u32>().ok())
                else {
                    return Err(format!(
                        "split = {text:?}: expected \"auto:N\" with N the number of districts"
                    ));
                };
                if n as usize != list.len() {
                    return Err(format!(
                        "split = \"auto:{n}\" but {} districts are listed: N must equal the number of districts",
                        list.len()
                    ));
                }
                if let Some(d) = list.iter().find(|d| d.polygon.is_some()) {
                    return Err(format!(
                        "district {} has a polygon and split = \"auto:{n}\" is set: give polygons for every district, or split alone",
                        d.map
                    ));
                }
                Cuts::Auto(n)
            }
            None => {
                if let Some(d) = list.iter().find(|d| d.polygon.is_none()) {
                    return Err(format!(
                        "district {} has no polygon: give a polygon for every district, or split = \"auto:{}\"",
                        d.map,
                        list.len()
                    ));
                }
                Cuts::Polygons
            }
        };
        let margin_hexes = slice
            .district_margin_hexes
            .unwrap_or(DEFAULT_DISTRICT_MARGIN_HEXES);
        if margin_hexes > 64 {
            return Err(format!(
                "district_margin_hexes = {margin_hexes}: expected 0 to 64"
            ));
        }
        Ok(Some(Districts {
            districts: list.clone(),
            cuts,
            margin_hexes,
        }))
    }
}

/// Checks a slice's own Target B keys on their own: the `[backdrop]`
/// ranges and the districts. (Whether a `[backdrop]` table agrees with the
/// target needs the command line too: [`check`].)
pub(crate) fn validate_slice(slice: &SliceSpec) -> Result<(), String> {
    if let Some(spec) = &slice.backdrop {
        Backdrop::from_spec(spec)?;
    }
    if let Some(spec) = &slice.routes {
        Routes::from_spec(spec)?;
    }
    Districts::from_slice(slice)?;
    Ok(())
}

/// A slice without its Target B keys: what the map stage's key hashes as
/// the slice (the effective values are hashed apart, by [`key_text`], and
/// only when they differ from the defaults).
pub(crate) fn cleared(slice: &SliceSpec) -> SliceSpec {
    SliceSpec {
        render_target: None,
        backdrop: None,
        routes: None,
        districts: None,
        split: None,
        district_margin_hexes: None,
        ..slice.clone()
    }
}

/// Everything effective about Target B for one map.
#[derive(Clone, PartialEq)]
pub struct Resolved {
    pub render_target: RenderTarget,
    /// `Some` exactly when the target is `backdrop`.
    pub backdrop: Option<Backdrop>,
    pub districts: Option<Districts>,
    /// The `[routes]` table (allowed under both targets; the defaults when
    /// there is none).
    pub routes: Routes,
}

/// The text of the key: the routes only when they are on.
impl fmt::Debug for Resolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Resolved");
        s.field("render_target", &self.render_target)
            .field("backdrop", &self.backdrop)
            .field("districts", &self.districts);
        if self.routes.coherent_routes {
            s.field("routes", &self.routes);
        }
        s.finish()
    }
}

impl Resolved {
    /// The effective Target B settings of `inputs`' slice: the slice's keys
    /// with the command line over them.
    pub fn of(inputs: &Inputs) -> Result<Resolved, String> {
        let render_target = inputs
            .render_target_cli
            .or(inputs.slice.render_target)
            .unwrap_or_default();
        let table = match (&inputs.slice.backdrop, inputs.backdrop_cli.is_empty()) {
            (None, true) => None,
            (slice, _) => Some(slice.clone().unwrap_or_default().over(&inputs.backdrop_cli)),
        };
        let backdrop = match (render_target, table) {
            (RenderTarget::Backdrop, table) => Some(Backdrop::from_spec_for(
                &table.unwrap_or_default(),
                inputs.slice.is_interior(),
            )?),
            (RenderTarget::Tiles, Some(_)) => {
                return Err(
                    "a [backdrop] table (or --backdrop) needs render_target = \"backdrop\" \
                     (or --render-target backdrop); set it, or remove the [backdrop] settings"
                        .to_owned(),
                );
            }
            (RenderTarget::Tiles, None) => None,
        };
        Ok(Resolved {
            render_target,
            backdrop,
            districts: Districts::from_slice(&inputs.slice)?,
            // The backdrop profile plans coherent routes unless the table
            // turns them off; the tile target keeps them off by default.
            routes: Routes::from_spec_for(
                &inputs.slice.routes.clone().unwrap_or_default(),
                render_target == RenderTarget::Backdrop,
            )?,
        })
    }

    /// Whether everything is at today's behaviour: the tile target, no
    /// districts and no coherent routes.
    pub fn is_default(&self) -> bool {
        self.render_target == RenderTarget::Tiles
            && self.districts.is_none()
            && !self.routes.coherent_routes
    }
}

/// The text hashed into the map stage's key: `None` (nothing is hashed)
/// while the target is `tiles` and the map has no districts, else every
/// effective value in a fixed order.
pub fn key_text(resolved: &Resolved) -> Option<String> {
    (!resolved.is_default()).then(|| format!("target-b-7 {resolved:?}"))
}

/// Resolves and validates this run's slice's Target B settings (every
/// range, every district rule, the `[backdrop]` table against the target),
/// failing before any stage runs. Layers are checked map by map by
/// `check_mode`, which calls this for each.
pub fn check(inputs: &Inputs) -> Result<(), ConvertError> {
    inputs.target_b().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLICE: &str =
        "name = \"t\"\nworldspace = \"W\"\nplugins = [\"A.esm\"]\nx = [0, 0]\ny = [0, 0]\n";

    fn slice(extra: &str) -> Result<SliceSpec, String> {
        SliceSpec::from_toml(&format!("{SLICE}{extra}"))
    }

    fn inputs(slice: SliceSpec) -> Inputs {
        let dir = std::env::temp_dir();
        Inputs {
            data_dir: dir.clone(),
            game: mir::GameVariant::Fallout3,
            f2: dir.clone(),
            f2_master: None,
            out: dir,
            slice,
            jobs: 1,
            calibration: foundry_render::Calibration::default(),
            backend: foundry_render::Backend::Cpu,
            outline: false,
            standalone: true,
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
            backdrop_cli: BackdropSpec::default(),
            logic_only: false,
        }
    }

    #[test]
    fn defaults_are_the_stated_ones_and_hash_nothing() {
        let b = Backdrop::from_spec(&BackdropSpec::default()).unwrap();
        assert!(b.is_default());
        assert_eq!(b.chunk_size, 256);
        assert_eq!(b.ceiling_cut_z, Some(180.0));
        assert!(b.fade);
        assert_eq!(b.fade_kerb_z, 60.0);
        assert_eq!(b.lower_level_dim, 0.55);
        assert_eq!(b.lower_level_desaturate, 0.25);
        // The backdrop profile's lighting.
        assert_eq!(
            (b.ambient_lift, b.shadow_floor, b.floor_calm),
            (0.35, 0.2, 0.15)
        );
        assert!(b.clean_descriptions && b.extended_art);
        assert!(b.under_floor && b.local_floor_cut);
        // The default's key text is the first pass's.
        assert_eq!(
            format!("{b:?}"),
            "Backdrop { chunk_size: 256, ceiling_cut_z: Some(180.0), fade: true, \
             fade_kerb_z: 60.0, lower_level_dim: 0.55, lower_level_desaturate: 0.25, \
             ambient_lift: 0.35, shadow_floor: 0.2, floor_calm: 0.15, \
             clean_descriptions: true, extended_art: true }"
        );
        // An interior's profile: the interior lower-level tone.
        let i = Backdrop::from_spec_for(&BackdropSpec::default(), true).unwrap();
        assert_eq!(
            (
                i.lower_level_desaturate,
                i.lower_level_ceiling,
                i.lower_level_contrast,
                i.lower_level_cool
            ),
            (0.35, 0.5, 0.1, 0.3)
        );
        assert_eq!(i, Backdrop::interior());
        assert_eq!((b.lower_level_contrast, b.lower_level_ceiling), (0.0, 1.0));
        let plain = inputs(slice("").unwrap());
        let resolved = plain.target_b().unwrap();
        assert!(resolved.is_default());
        assert_eq!(resolved.render_target, RenderTarget::Tiles);
        assert!(resolved.backdrop.is_none() && resolved.districts.is_none());
        assert_eq!(key_text(&resolved), None);
        // The tile target written out, and every other key left alone, is
        // the same: nothing to hash.
        let tiles = inputs(slice("render_target = \"tiles\"\n").unwrap());
        assert_eq!(key_text(&tiles.target_b().unwrap()), None);
        assert!(check(&tiles).is_ok());
    }

    #[test]
    fn a_slice_without_the_keys_serialises_and_hashes_as_before() {
        let s = slice("").unwrap();
        assert!(!s.to_toml().contains("render_target"));
        assert!(!s.to_toml().contains("backdrop"));
        assert!(!s.to_toml().contains("districts"));
        // The cleared slice of a slice with every key is the bare slice's.
        let full = slice(
            "render_target = \"backdrop\"\nsplit = \"auto:2\"\ndistrict_margin_hexes = 4\n\
             [backdrop]\nchunk_size = 128\n\
             [[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n",
        )
        .unwrap();
        assert_eq!(cleared(&full), s);
        assert_eq!(cleared(&full).to_toml(), s.to_toml());
        // And a slice with the keys survives its own round trip.
        assert_eq!(SliceSpec::from_toml(&full.to_toml()), Ok(full));
    }

    #[test]
    fn keys_merge_one_by_one_unknown_ones_are_refused_and_the_cli_parses() {
        let file: BackdropSpec = toml::from_str("chunk_size = 128\nfade_kerb_z = 40").unwrap();
        let cli = BackdropSpec::parse_assignment("chunk_size=512").unwrap();
        let both = file.over(&cli);
        assert_eq!(both.chunk_size, Some(512));
        assert_eq!(both.fade_kerb_z, Some(40.0));
        assert!(toml::from_str::<BackdropSpec>("chunk = 1").is_err());
        assert!(BackdropSpec::parse_assignment("nonsense=1").is_err());
        assert!(BackdropSpec::parse_assignment("fade").is_err());
        assert!(BackdropSpec::parse_assignment("fade=").is_err());
        assert!(BackdropSpec::parse_assignment("Fade=true").is_err());
        assert_eq!(
            BackdropSpec::parse_assignment("fade=false").unwrap().fade,
            Some(false)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("ambient_lift=1")
                .unwrap()
                .ambient_lift,
            Some(1.0)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("ceiling_cut_z=off")
                .unwrap()
                .ceiling_cut_z,
            Some(CeilingCut::Off)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("ceiling_cut_z=\"off\"")
                .unwrap()
                .ceiling_cut_z,
            Some(CeilingCut::Off)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("ceiling_cut_z=0")
                .unwrap()
                .ceiling_cut_z,
            Some(CeilingCut::Off)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("ceiling_cut_z=200")
                .unwrap()
                .ceiling_cut_z,
            Some(CeilingCut::Z(200.0))
        );
        // A wrong type is refused with the key named.
        let error = BackdropSpec::parse_assignment("chunk_size=big").unwrap_err();
        assert!(error.contains("--backdrop chunk_size=big"), "{error}");
        assert!(BackdropSpec::parse_assignment("ceiling_cut_z=soon").is_err());
        assert!(BackdropSpec::parse_assignment("fade_kerb_z=high").is_err());
        assert!("tiles".parse::<RenderTarget>().is_ok());
        assert!("both".parse::<RenderTarget>().is_err());
        assert!(slice("render_target = \"both\"\n").is_err());
    }

    #[test]
    fn ranges_are_checked_with_clear_errors() {
        let on = |text: &str| {
            Backdrop::from_spec(&BackdropSpec::parse_assignment(text).unwrap()).map(|_| ())
        };
        for good in [
            "chunk_size=64",
            "chunk_size=128",
            "chunk_size=512",
            "ceiling_cut_z=off",
            "ceiling_cut_z=0",
            "ceiling_cut_z=5000",
            "fade_kerb_z=0",
            "lower_level_dim=1",
            "ambient_lift=0.3",
            "shadow_floor=0.2",
            "floor_calm=1",
            "under_floor=false",
            "local_floor_cut=false",
            "lower_level_contrast=0",
            "lower_level_contrast=1",
            "lower_level_ceiling=0.4",
            "lower_level_cool=0.3",
            "lower_level_cool=0",
        ] {
            assert!(on(good).is_ok(), "{good}");
        }
        for bad in [
            "chunk_size=100",
            "chunk_size=0",
            "chunk_size=1024",
            "ceiling_cut_z=-5",
            "ceiling_cut_z=6000",
            "fade_kerb_z=-1",
            "lower_level_dim=1.5",
            "lower_level_desaturate=-0.1",
            "ambient_lift=2",
            "shadow_floor=-1",
            "floor_calm=1.01",
            "lower_level_contrast=-0.1",
            "lower_level_contrast=1.5",
            "lower_level_ceiling=2",
            "lower_level_ceiling=0",
            "lower_level_cool=1.2",
        ] {
            let error = on(bad).expect_err(bad);
            assert!(
                error.starts_with("[backdrop] "),
                "{bad}: {error} names the table"
            );
            assert!(error.contains("expected"), "{bad}: {error}");
            assert!(
                error.contains(bad.split('=').next().unwrap()),
                "{bad}: {error} names the key"
            );
        }
        // A slice file with a bad value is refused when it is read.
        assert!(
            slice("render_target = \"backdrop\"\n[backdrop]\nchunk_size = 100\n")
                .unwrap_err()
                .contains("chunk_size")
        );
    }

    #[test]
    fn floor_structure_and_under_floor_keys_parse_validate_and_key_only_when_set() {
        let d = Backdrop::default();
        assert_eq!(d.floor_mode, FloorMode::NavmeshFlat);
        assert_eq!(
            (
                d.floorplate.edge_strength,
                d.floorplate.edge_width_px,
                d.floorplate.threshold_strength
            ),
            (0.32, 6, 0.22)
        );
        assert!(d.structure.on);
        assert_eq!(
            (
                d.structure.doorway_z,
                d.structure.stilt_min_slenderness,
                d.structure.stilt_max_base_area
            ),
            (220.0, 3.0, 22_500.0)
        );
        assert_eq!(d.under_floor_tile_cap, 3000);
        assert!(d.underfloor_plane && !d.fade_floor_tiles());
        // The defaults add nothing to the key text; the report prints them.
        assert!(!format!("{d:?}").contains("floor_mode"));
        assert_eq!(d.lines().len(), 4);

        let read = |text: &str| -> Result<Backdrop, String> {
            let spec: BackdropSpec = toml::from_str(text).map_err(|e| e.to_string())?;
            Backdrop::from_spec(&spec)
        };
        let b = read(
            "floor_mode = \"navmesh_flat\"\nstructure_filter = true\ndoorway_z = 100\n\
             stilt_min_slenderness = 6\nstilt_max_base_area = 2500\nunder_floor_tile_cap = 1200\n\
             underfloor_plane = true\n[floorplate]\nedge_strength = 0.5\nedge_width_px = 2\n\
             threshold_strength = 0.1\n",
        )
        .unwrap();
        assert_eq!(b.floor_mode, FloorMode::NavmeshFlat);
        assert_eq!(
            b.floorplate,
            Floorplate {
                edge_strength: 0.5,
                edge_width_px: 2,
                threshold_strength: 0.1
            }
        );
        assert_eq!(
            b.structure,
            StructureFilter {
                on: true,
                doorway_z: 100.0,
                stilt_min_slenderness: 6.0,
                stilt_max_base_area: 2500.0
            }
        );
        assert_eq!((b.under_floor_tile_cap, b.underfloor_plane), (1200, true));
        assert_eq!(b.lines().len(), 4);
        assert!(b.lines()[3].contains("navmesh_flat"), "{:?}", b.lines());
        // The plate's keys may stand in [backdrop] itself, not in both.
        let flat = read("edge_strength = 0.6\nedge_width_px = 4\n").unwrap();
        assert_eq!(
            (flat.floorplate.edge_strength, flat.floorplate.edge_width_px),
            (0.6, 4)
        );
        let twice = read("edge_strength = 0.6\n[floorplate]\nedge_strength = 0.4\n").unwrap_err();
        assert!(
            twice.contains("edge_strength") && twice.contains("keep one"),
            "{twice}"
        );
        // The command line takes plain and dotted keys, merged key by key.
        let cli = BackdropSpec::parse_assignment("floorplate.edge_width_px=5").unwrap();
        let file: BackdropSpec = toml::from_str("[floorplate]\nedge_strength = 0.2\n").unwrap();
        let both = Backdrop::from_spec(&file.over(&cli)).unwrap();
        assert_eq!(
            (both.floorplate.edge_strength, both.floorplate.edge_width_px),
            (0.2, 5)
        );
        assert_eq!(
            BackdropSpec::parse_assignment("floor_mode=navmesh_flat")
                .unwrap()
                .floor_mode,
            Some(FloorMode::NavmeshFlat)
        );
        assert!(BackdropSpec::parse_assignment("floor_mode=flat").is_err());
        assert!(BackdropSpec::parse_assignment(".edge_strength=1").is_err());
        assert!(BackdropSpec::parse_assignment("floorplate.colour=1").is_err());
        // Ranges.
        let on = |text: &str| {
            Backdrop::from_spec(&BackdropSpec::parse_assignment(text).unwrap()).map(|_| ())
        };
        for good in [
            "edge_strength=0",
            "edge_strength=1",
            "edge_width_px=1",
            "edge_width_px=16",
            "threshold_strength=1",
            "doorway_z=1",
            "stilt_min_slenderness=1",
            "stilt_max_base_area=1",
            "under_floor_tile_cap=0",
            "under_floor_tile_cap=16383",
            "structure_filter=true",
            "underfloor_plane=true",
        ] {
            assert!(on(good).is_ok(), "{good}");
        }
        for bad in [
            "edge_strength=1.5",
            "edge_width_px=0",
            "edge_width_px=17",
            "threshold_strength=-0.1",
            "doorway_z=0",
            "doorway_z=3000",
            "stilt_min_slenderness=0.5",
            "stilt_max_base_area=0",
            "under_floor_tile_cap=20000",
        ] {
            let error = on(bad).expect_err(bad);
            assert!(error.starts_with("[backdrop] "), "{bad}: {error}");
            assert!(
                error.contains(bad.split('=').next().unwrap()),
                "{bad}: {error} names the key"
            );
        }
        // Each key changes the map stage's key; restating a default does not.
        let key = |extra: &str| {
            let r = inputs(
                slice(&format!(
                    "render_target = \"backdrop\"\n[backdrop]\n{extra}\n"
                ))
                .unwrap(),
            )
            .target_b()
            .unwrap();
            key_text(&r).expect("backdrop is hashed")
        };
        let base = key("");
        assert_eq!(
            base,
            key(
                "floor_mode = \"navmesh_flat\"\nedge_strength = 0.32\nedge_width_px = 6\n\
                 threshold_strength = 0.22\nstructure_filter = true\ndoorway_z = 220\n\
                 stilt_min_slenderness = 3\nstilt_max_base_area = 22500\n\
                 under_floor_tile_cap = 3000\nunderfloor_plane = true"
            )
        );
        for changed in [
            "floor_mode = \"as_built\"",
            "edge_strength = 0.4",
            "edge_width_px = 4",
            "threshold_strength = 0.3",
            "structure_filter = false",
            "doorway_z = 100",
            "stilt_min_slenderness = 5",
            "stilt_max_base_area = 1000",
            "under_floor_tile_cap = 2000",
            "underfloor_plane = false",
        ] {
            assert_ne!(base, key(changed), "{changed}");
        }
    }

    #[test]
    fn a_backdrop_table_needs_the_backdrop_target() {
        let s = slice("[backdrop]\nchunk_size = 128\n").unwrap();
        let mut i = inputs(s);
        let error = i.target_b().unwrap_err().to_string();
        assert!(
            error.contains("render_target = \"backdrop\"")
                && error.contains("--render-target backdrop"),
            "{error}"
        );
        assert!(check(&i).is_err());
        // The command line may supply the target.
        i.render_target_cli = Some(RenderTarget::Backdrop);
        let r = i.target_b().unwrap();
        assert_eq!(r.backdrop.as_ref().unwrap().chunk_size, 128);
        // --backdrop alone, with the tile target, is the same error.
        let mut j = inputs(slice("").unwrap());
        j.backdrop_cli = BackdropSpec::parse_assignment("fade=false").unwrap();
        assert!(j.target_b().is_err());
        j.render_target_cli = Some(RenderTarget::Backdrop);
        let b = j.target_b().unwrap().backdrop.unwrap();
        assert!(!b.fade && b.chunk_size == 256);
        // The command line wins key by key over the slice's table, and the
        // slice may name the target while the command line says tiles.
        let mut k = inputs(
            slice("render_target = \"backdrop\"\n[backdrop]\nchunk_size = 128\nfade = false\n")
                .unwrap(),
        );
        k.backdrop_cli = BackdropSpec::parse_assignment("chunk_size=64").unwrap();
        let b = k.target_b().unwrap().backdrop.unwrap();
        assert_eq!((b.chunk_size, b.fade), (64, false));
        k.render_target_cli = Some(RenderTarget::Tiles);
        assert!(k.target_b().is_err());
        // The backdrop target with no table: every default.
        let bare = inputs(slice("render_target = \"backdrop\"\n").unwrap());
        assert!(bare.target_b().unwrap().backdrop.unwrap().is_default());
    }

    #[test]
    fn the_key_text_changes_with_every_effective_value() {
        let on = |extra: &str| {
            let r = inputs(slice(&format!("render_target = \"backdrop\"\n{extra}")).unwrap())
                .target_b()
                .unwrap();
            key_text(&r).expect("backdrop is hashed")
        };
        let base = on("");
        // A table that restates the defaults is the same key.
        assert_eq!(
            base,
            on(
                "[backdrop]\nchunk_size = 256\nceiling_cut_z = 180\nfade = true\nfade_kerb_z = 60\n\
                lower_level_dim = 0.55\nclean_descriptions = true\n"
            )
        );
        for changed in [
            "chunk_size = 128",
            "ceiling_cut_z = \"off\"",
            "fade = false",
            "fade_kerb_z = 80",
            "lower_level_dim = 0.3",
            "lower_level_desaturate = 0.5",
            "ambient_lift = 0.1",
            "shadow_floor = 0.1",
            "floor_calm = 0.2",
            "clean_descriptions = false",
            "extended_art = false",
            "under_floor = false",
            "local_floor_cut = false",
            "lower_level_contrast = 0.3",
            "lower_level_ceiling = 0.8",
        ] {
            assert_ne!(base, on(&format!("[backdrop]\n{changed}\n")), "{changed}");
        }
        // The first pass's keys are hashed as before: the defaults of the
        // later keys add nothing to the text.
        assert!(!base.contains("under_floor") && !base.contains("lower_level_ceiling"));
        assert!(base.contains("extended_art: true }"), "{base}");
        // Districts hash too, with the tile target.
        let split = |extra: &str| {
            let s = slice(&format!(
                "split = \"auto:2\"\n{extra}[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n"
            ))
            .unwrap();
            key_text(&inputs(s).target_b().unwrap()).expect("districts are hashed")
        };
        assert_ne!(split(""), split("district_margin_hexes = 4\n"));
        assert_eq!(split(""), split("district_margin_hexes = 8\n"));
    }

    #[test]
    fn routes_defaults_merge_ranges_and_cli_form() {
        let r = Routes::from_spec(&RoutesSpec::default()).unwrap();
        assert!(r.is_default() && !r.coherent_routes);
        assert_eq!(
            (r.widen_hexes, r.max_crossings, r.min_crossing_spacing_hexes),
            (1, 8, 12)
        );
        assert!(r.prune_dead_ends);
        assert_eq!((r.dead_end_max_hexes, r.dead_end_neck_hexes), (24, 2));
        assert_eq!((r.route_floor_lift, r.off_route_calm), (0.10, 0.05));
        assert_eq!(r.clearance_cut_z, Some(150.0));
        // Merging key by key; unknown keys refused.
        let file: RoutesSpec = toml::from_str("coherent_routes = true\nwiden_hexes = 2").unwrap();
        let over = RoutesSpec::parse_assignment("widen_hexes=0").unwrap();
        let both = file.over(&over);
        assert_eq!(
            (both.coherent_routes, both.widen_hexes),
            (Some(true), Some(0))
        );
        assert!(toml::from_str::<RoutesSpec>("widen = 1").is_err());
        assert!(RoutesSpec::parse_assignment("widen_hexes").is_err());
        assert!(RoutesSpec::parse_assignment("Widen=1").is_err());
        assert!(RoutesSpec::parse_assignment("widen_hexes=wide").is_err());
        for (text, want) in [
            ("clearance_cut_z=off", Some(CeilingCut::Off)),
            ("clearance_cut_z=\"off\"", Some(CeilingCut::Off)),
            ("clearance_cut_z=0", Some(CeilingCut::Off)),
            ("clearance_cut_z=120", Some(CeilingCut::Z(120.0))),
        ] {
            assert_eq!(
                RoutesSpec::parse_assignment(text).unwrap().clearance_cut_z,
                want,
                "{text}"
            );
        }
        let error = RoutesSpec::parse_assignment("clearance_cut_z=soon").unwrap_err();
        assert!(error.contains("--routes"), "{error}");
        let off = Routes::from_spec(&RoutesSpec::parse_assignment("clearance_cut_z=off").unwrap())
            .unwrap();
        assert_eq!(off.clearance_cut_z, None);
        let on = |text: &str| Routes::from_spec(&RoutesSpec::parse_assignment(text).unwrap());
        for good in [
            "widen_hexes=0",
            "widen_hexes=3",
            "max_crossings=1",
            "max_crossings=64",
            "min_crossing_spacing_hexes=0",
            "dead_end_max_hexes=1000",
            "dead_end_neck_hexes=16",
            "route_floor_lift=0",
            "route_floor_lift=0.3",
            "off_route_calm=0.3",
            "clearance_cut_z=5000",
            "prune_dead_ends=false",
        ] {
            assert!(on(good).is_ok(), "{good}");
        }
        for bad in [
            "widen_hexes=4",
            "max_crossings=0",
            "max_crossings=65",
            "min_crossing_spacing_hexes=201",
            "dead_end_max_hexes=1001",
            "dead_end_neck_hexes=17",
            "route_floor_lift=0.31",
            "route_floor_lift=-0.01",
            "off_route_calm=1",
            "clearance_cut_z=-1",
            "clearance_cut_z=6000",
        ] {
            let error = on(bad).expect_err(bad);
            assert!(error.starts_with("[routes] "), "{bad}: {error}");
            assert!(error.contains("expected"), "{bad}: {error}");
            assert!(
                error.contains(bad.split('=').next().unwrap()),
                "{bad}: {error}"
            );
        }
        // A slice file with a bad value is refused when it is read.
        assert!(
            slice("[routes]\nwiden_hexes = 9\n")
                .unwrap_err()
                .contains("widen_hexes")
        );
    }

    #[test]
    fn routes_are_allowed_under_both_targets_and_hash_only_when_on() {
        let on = |extra: &str| {
            let r = inputs(slice(&format!("render_target = \"backdrop\"\n{extra}")).unwrap())
                .target_b()
                .unwrap();
            key_text(&r).expect("backdrop is hashed")
        };
        // The backdrop profile plans routes: off by the table, every other
        // key is inert and the key text the same.
        let base = on("[routes]\ncoherent_routes = false\n");
        let inert = "[routes]\ncoherent_routes = false\nwiden_hexes = 3\nmax_crossings = 2\n\
                     clearance_cut_z = \"off\"\nprune_dead_ends = false\nroute_floor_lift = 0.2\n";
        assert_eq!(base, on(inert));
        assert_eq!(on(""), on("[routes]\ncoherent_routes = true\n"));
        let inert = "[routes]\nwiden_hexes = 3\nmax_crossings = 2\nclearance_cut_z = \"off\"\n\
                     prune_dead_ends = false\nroute_floor_lift = 0.2\n";
        let r = inputs(slice(inert).unwrap()).target_b().unwrap().routes;
        assert_eq!(r.key_text(), "");
        // On: it hashes, and each key changes the text.
        let routed = on("[routes]\ncoherent_routes = true\n");
        assert_ne!(base, routed);
        assert!(routed.contains("coherent_routes: true"), "{routed}");
        for changed in [
            "widen_hexes = 2",
            "max_crossings = 4",
            "min_crossing_spacing_hexes = 20",
            "prune_dead_ends = false",
            "dead_end_max_hexes = 10",
            "dead_end_neck_hexes = 1",
            "route_floor_lift = 0.2",
            "off_route_calm = 0.0",
            "clearance_cut_z = \"off\"",
        ] {
            assert_ne!(
                routed,
                on(&format!("[routes]\ncoherent_routes = true\n{changed}\n")),
                "{changed}"
            );
        }
        // Allowed with the tile target too: no error, and nothing hashed
        // until the routes are on.
        let tiles = inputs(slice("[routes]\nwiden_hexes = 2\n").unwrap());
        let resolved = tiles.target_b().unwrap();
        assert!(resolved.is_default() && key_text(&resolved).is_none());
        assert!(check(&tiles).is_ok());
        let coherent = inputs(slice("[routes]\ncoherent_routes = true\n").unwrap());
        assert!(key_text(&coherent.target_b().unwrap()).is_some());
        // The slice's own key text leaves the table out.
        let with = slice("[routes]\ncoherent_routes = true\n").unwrap();
        assert_eq!(cleared(&with), slice("").unwrap());
        assert_eq!(SliceSpec::from_toml(&with.to_toml()), Ok(with));
        assert!(!slice("").unwrap().to_toml().contains("routes"));
    }

    #[test]
    fn districts_are_validated() {
        let two = "[[districts]]\nmap = \"north\"\npolygon = [[0, 0], [10, 0], [10, 10]]\n\
                   [[districts]]\nmap = \"south\"\npolygon = [[0, 0], [0, -10], [-10, -10]]\n";
        let d = Districts::from_slice(&slice(two).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(d.cuts, Cuts::Polygons);
        assert_eq!(d.margin_hexes, 8);
        assert_eq!(d.districts[0].polygon.as_ref().unwrap().len(), 3);
        // Auto: N equals the number of districts; entrance allowed.
        let auto = "split = \"auto:2\"\n[[districts]]\nmap = \"north\"\nentrance = [1, 2.5]\n\
                    [[districts]]\nmap = \"south\"\n";
        let d = Districts::from_slice(&slice(auto).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(d.cuts, Cuts::Auto(2));
        assert_eq!(d.districts[0].entrance, Some([1.0, 2.5]));
        // None at all: no districts.
        assert_eq!(Districts::from_slice(&slice("").unwrap()), Ok(None));

        let refused = |extra: &str, needle: &str| {
            let error = slice(extra).expect_err(extra);
            assert!(error.contains(needle), "{extra}: {error}");
        };
        // split / margin without districts.
        refused("split = \"auto:2\"\n", "split needs [[maps.districts]]");
        refused("district_margin_hexes = 4\n", "district_margin_hexes needs");
        // Counts.
        refused("[[districts]]\nmap = \"a\"\nentrance = [0, 0]\n", "2 to 8");
        // N must equal the number of districts.
        refused(
            "split = \"auto:3\"\n[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n",
            "N must equal the number of districts",
        );
        refused(
            "split = \"halves\"\n[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n",
            "expected \"auto:N\"",
        );
        // No polygon, no split.
        refused(
            "[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n",
            "district a has no polygon",
        );
        // Only one polygon.
        refused(
            "[[districts]]\nmap = \"a\"\npolygon = [[0, 0], [1, 0], [1, 1]]\n[[districts]]\nmap = \"b\"\n",
            "district b has no polygon",
        );
        // A polygon with split.
        refused(
            "split = \"auto:2\"\n[[districts]]\nmap = \"a\"\npolygon = [[0, 0], [1, 0], [1, 1]]\n[[districts]]\nmap = \"b\"\n",
            "has a polygon and split",
        );
        // Polygon shape.
        refused(
            "[[districts]]\nmap = \"a\"\npolygon = [[0, 0], [1, 0]]\n[[districts]]\nmap = \"b\"\npolygon = [[0, 0], [1, 0], [1, 1]]\n",
            "at least 3",
        );
        refused(
            "[[districts]]\nmap = \"a\"\npolygon = [[0, 0], [1, 1], [2, 2]]\n[[districts]]\nmap = \"b\"\npolygon = [[0, 0], [1, 0], [1, 1]]\n",
            "encloses no area",
        );
        refused(
            "[[districts]]\nmap = \"a\"\npolygon = [[0, 0, 1], [1, 0], [1, 1]]\n[[districts]]\nmap = \"b\"\npolygon = [[0, 0], [1, 0], [1, 1]]\n",
            "a point is [x, y]",
        );
        // Stems.
        refused(
            "split = \"auto:2\"\n[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"a\"\n",
            "share the map stem",
        );
        refused(
            "split = \"auto:2\"\n[[districts]]\nmap = \"ninechars\"\n[[districts]]\nmap = \"b\"\n",
            "1 to 8",
        );
        refused(
            "split = \"auto:2\"\n[[districts]]\nmap = \"Up\"\n[[districts]]\nmap = \"b\"\n",
            "1 to 8",
        );
        // Unknown keys and a wrong margin.
        refused(
            "split = \"auto:2\"\n[[districts]]\nmap = \"a\"\nregion = 1\n[[districts]]\nmap = \"b\"\n",
            "region",
        );
        refused(
            "split = \"auto:2\"\ndistrict_margin_hexes = 65\n[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n",
            "district_margin_hexes = 65",
        );
    }

    #[test]
    fn check_mode_passes_the_backdrop_and_districts_and_refuses_a_bad_table() {
        // Both are wired: `check_mode`, which every map-building stage
        // calls first, lets them through.
        let mut i = inputs(slice("render_target = \"backdrop\"\n").unwrap());
        assert!(i.check_mode().is_ok());
        i.render_target_cli = Some(RenderTarget::Backdrop);
        i.slice = slice("").unwrap();
        assert!(i.check_mode().is_ok());
        i.render_target_cli = None;
        i.slice =
            slice("split = \"auto:2\"\n[[districts]]\nmap = \"a\"\n[[districts]]\nmap = \"b\"\n")
                .unwrap();
        assert!(i.check_mode().is_ok());
        // A bad table is refused by `check`.
        let bad = inputs(slice("[backdrop]\nfade = true\n").unwrap());
        assert!(check(&bad).is_err());
        assert!(bad.check_mode().is_err());
    }
}
