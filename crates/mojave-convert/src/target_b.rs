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

impl<'de> Deserialize<'de> for CeilingCut {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct CutVisitor;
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
                        "ceiling_cut_z = {v:?}: expected a height, 0, or \"off\""
                    )))
                }
            }
        }
        d.deserialize_any(CutVisitor)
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
        }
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
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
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
#[derive(Debug, Clone, PartialEq, Serialize)]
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
            ambient_lift: 0.0,
            shadow_floor: 0.0,
            floor_calm: 0.0,
            clean_descriptions: true,
            extended_art: true,
        }
    }
}

impl Backdrop {
    /// The defaults with the table's keys laid over them, validated.
    pub fn from_spec(spec: &BackdropSpec) -> Result<Self, String> {
        let d = Backdrop::default();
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
        ] {
            if !(value.is_finite() && (0.0..=1.0).contains(&value)) {
                return bad(key, value, "0 to 1");
            }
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
        vec![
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
        ]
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
        districts: None,
        split: None,
        district_margin_hexes: None,
        ..slice.clone()
    }
}

/// Everything effective about Target B for one map.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub render_target: RenderTarget,
    /// `Some` exactly when the target is `backdrop`.
    pub backdrop: Option<Backdrop>,
    pub districts: Option<Districts>,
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
            (RenderTarget::Backdrop, table) => {
                Some(Backdrop::from_spec(&table.unwrap_or_default())?)
            }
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
        })
    }

    /// Whether everything is at today's behaviour: the tile target and no
    /// districts.
    pub fn is_default(&self) -> bool {
        self.render_target == RenderTarget::Tiles && self.districts.is_none()
    }
}

/// The text hashed into the map stage's key: `None` (nothing is hashed)
/// while the target is `tiles` and the map has no districts, else every
/// effective value in a fixed order.
pub fn key_text(resolved: &Resolved) -> Option<String> {
    (!resolved.is_default()).then(|| format!("target-b-1 {resolved:?}"))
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
        assert_eq!(
            (b.ambient_lift, b.shadow_floor, b.floor_calm),
            (0.0, 0.0, 0.0)
        );
        assert!(b.clean_descriptions && b.extended_art);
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
        ] {
            assert_ne!(base, on(&format!("[backdrop]\n{changed}\n")), "{changed}");
        }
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
