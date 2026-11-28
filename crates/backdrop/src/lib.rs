//! Target B: composes each elevation's painted backdrop and writes it into a
//! mod layer through [`emit::backdrop`]. See `docs/contracts.md` section 12.
//!
//! # Composition
//!
//! Every plane is in **map screen space** (contracts 9 and 12.1:
//! `HexGrid::default()`, origin zero); a [`Planes`] value covers the
//! rectangle `origin .. origin + (width, height)` of it. Per elevation
//! ([`compose`]), at every map screen pixel:
//!
//! 1. the **ground** colour, if painted (not 0), at depth 0 and no fade;
//! 2. over it the **statics** colour, if painted, with the statics' own
//!    depth (`hex + 1` for upright geometry standing on `hex`, 0 for
//!    floor) and fade (kept only where depth is 1 or more, and only with
//!    [`Options::fade`] on);
//! 3. where neither painted anything and a **lower** elevation is given,
//!    the lower elevation's finished colour at the *same* map screen pixel,
//!    put through the dim table ([`lower_table`]) at depth 0 and no fade.
//!    Elevations share one projection, so no storey offset applies.
//!
//! The result is cropped to the bounding box of every painted pixel,
//! context from below included (so an upper storey shows the dimmed
//! ground around it rather than black). An elevation where neither the
//! ground nor the statics paint a pixel has no backdrop at all, whatever
//! `lower` holds, and is reported as skipped.
//!
//! **The dim table** maps each palette index to another: the entry's
//! display colour in Oklab (as `quantize` measures colour), its light
//! scaled by [`Options::lower_dim`] (a linear-light factor, which is the
//! cube root of it on all three Oklab coordinates), its chroma by
//! `1 - `[`Options::lower_desaturate`], then the nearest palette entry by
//! Oklab distance among the mapped entries 1 to 228 (ties to the lower
//! index). Index 0 stays 0, and the animated and reserved entries 229 to
//! 255 map to themselves and are never a target, so the table never
//! produces 0, a cycling colour or the red pulse from a static one.
//!
//! Three more dials ([`LowerTone`]) make dimmed context read as background
//! on bright neutral interiors without crushing dark exteriors; at their
//! defaults the table is exactly the one above. On the dimmed lightness
//! `L1 = L · cbrt(lower_dim)`:
//!
//! - **Lightness ceiling** ([`Options::lower_ceiling`], `c`, default 1:
//!   off): a soft knee, `L2 = L1 / (1 + (L1 / c)^4)^(1/4)`. Light well under
//!   `c` barely moves (half of `c` loses 1.5 %), light above it is pressed
//!   towards `c`: pale grey shelves come down, dark rust stays.
//! - **Contrast** ([`Options::lower_contrast`], `k`, default 0): `L3 =
//!   P + (L2 − P)(1 − k)` about the pivot `P` = [`LOWER_PIVOT`], a flatter
//!   haze, as distance does.
//! - **Cool shift** ([`Options::lower_cool`], `s`, default 0): the Oklab
//!   `b` axis moved towards blue by `0.04 s L3` and `a` towards green by
//!   `0.01 s L3`, after the chroma is scaled by `(1 − desaturate) L3 / L`.
//!   A light, cool cast reads as "further away"; proportional to the
//!   lightness, so near-black entries do not turn blue.
//!
//! # The under-floor plane
//!
//! [`ElevationInput::under_floor`] is what lies under the statics (the
//! slicer's floor-only plane over the ground): the floor a wall the engine
//! fades around the player should show. It is composed with the rest, on
//! the same canvas and cropped with it, into [`Composed::under_floor`]: its
//! colour where the composed pixel stands upright (depth 1 or more), 0
//! everywhere else, since under a floor pixel it is the floor itself and
//! the dimmed context from below is floor too. Zeros compress to nothing.
//!
//! With [`Options::underfloor_plane`] (an engine that reads plane bit 3,
//! `docs/vault-engine-briefs/backdrop-underfloor-plane.md`) the writer
//! ships it as plane bit 3, keeping only the pixels under faded paint.
//! Without it (the default, and the pinned engine) nothing of it is
//! written and every byte is as before, but [`compose`] still returns it,
//! so the caller can cut fallback floor tiles from it.
//!
//! # Placement: map screen space to the `.bkd` record
//!
//! The engine (`vault_render::map::backdrop`, `canvas_offset`) draws image
//! pixel (0, 0) at canvas point `R_view(origin_hex) - origin_px`, where
//! `R_view(h)` is `view.grid.hex_reference(h)` (the SPEC-003 reference
//! corner of a hex, `vault_formats::geometry`). A view's grid is the
//! default grid moved by its origin `O`: `hex_reference` adds `O` to the
//! default grid's corner `R0(h)`, so `R_view(h) = O + R0(h)`, and map
//! screen point `p` is canvas point `O + p` (floor squares and object
//! anchors move the same way). For the image's pixel (0, 0) to sit at map
//! screen point `origin`:
//!
//! ```text
//! O + R0(origin_hex) - origin_px = O + origin
//! origin_px = R0(origin_hex) - origin
//! ```
//!
//! `O` cancels, so the placement is exact at every scroll position and
//! zoom, for any choice of hex. `emit::backdrop::placement` takes the hex
//! under `origin` (`HexGrid::pick_hex`), or hex 0 off the grid. A hex's
//! reference corner lies 16 pixels left of and 8 above its centre
//! (`hex_center`). The tests pin this with `vault_formats::geometry`
//! directly: a pixel painted at a hex centre picks that hex in scrolled
//! views.
//!
//! # Output
//!
//! [`compose_and_write`] writes `maps/<map>.bkd` and its chunks with
//! suppression [`Options::suppression`] (`Walls` by default: the blockers
//! of contract 12.2 keep every world role and are never drawn) and
//! returns a [`Report`]; [`Report::to_markdown`] is the section for
//! `map-report.md`. Same input, same bytes: nothing here depends on time,
//! threads or hash order.

use emit::ModLayer;
use emit::backdrop::{DEFAULT_CHUNK_SIZE, ElevationPlanes};
use std::fmt::Write as _;
use vault_formats::Palette;
use vault_formats::backdrop::{MAX_DEPTH, MAX_DIMENSION, Suppression};

/// The last index a static image may hold; 229 to 255 animate or are
/// reserved.
pub const LAST_STATIC_INDEX: u8 = 228;

/// One layer of pixels in map screen space (`docs/contracts.md` 12.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Planes {
    /// The map screen point of pixel (0, 0).
    pub origin: [i32; 2],
    pub width: u32,
    pub height: u32,
    /// Palette index per pixel, row-major; 0 is nothing painted.
    pub colour: Vec<u8>,
    /// Per pixel: 0 floor, `hex + 1` (1 to 40000) upright on `hex`. Empty
    /// means 0 everywhere.
    pub depth: Vec<u16>,
    /// Per pixel 0 or 1; meaningful only where depth is 1 or more. Empty
    /// means 0 everywhere.
    pub fade: Vec<u8>,
}

impl Planes {
    /// `width` by `height` pixels at `origin`, nothing painted.
    pub fn blank(origin: [i32; 2], width: u32, height: u32) -> Self {
        let pixels = width as usize * height as usize;
        Self {
            origin,
            width,
            height,
            colour: vec![0; pixels],
            depth: vec![0; pixels],
            fade: vec![0; pixels],
        }
    }

    fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }

    fn depth_at(&self, at: usize) -> u16 {
        self.depth.get(at).copied().unwrap_or(0)
    }

    fn fade_at(&self, at: usize) -> bool {
        self.fade.get(at).is_some_and(|f| *f != 0)
    }

    /// Lengths, value ranges and extent.
    fn check(&self, name: &str) -> Result<(), Error> {
        let bad = |message: String| Err(Error::Input(format!("{name}: {message}")));
        let pixels = self.pixels();
        if self.colour.len() != pixels {
            return bad(format!(
                "{} colour bytes for {} by {} pixels",
                self.colour.len(),
                self.width,
                self.height
            ));
        }
        for (plane, len) in [("depth", self.depth.len()), ("fade", self.fade.len())] {
            if len != 0 && len != pixels {
                return bad(format!("{len} {plane} values for {pixels} pixels"));
            }
        }
        if let Some(at) = self.depth.iter().position(|d| *d > MAX_DEPTH) {
            return bad(format!(
                "pixel {at} has depth {}, above {MAX_DEPTH}",
                self.depth[at]
            ));
        }
        if let Some(at) = self.fade.iter().position(|f| *f > 1) {
            return bad(format!("pixel {at} has fade {}, not 0 or 1", self.fade[at]));
        }
        for axis in 0..2 {
            let size = [self.width, self.height][axis];
            if i64::from(self.origin[axis]) + i64::from(size) > i64::from(i32::MAX) {
                return bad("the planes reach past the coordinate range".into());
            }
        }
        Ok(())
    }

    /// The map screen rectangle `[x0, y0, x1, y1]` (half-open) of the
    /// painted pixels, if any.
    fn painted_box(&self) -> Option<[i64; 4]> {
        let width = self.width as usize;
        let mut found: Option<[i64; 4]> = None;
        for (at, colour) in self.colour.iter().enumerate() {
            if *colour == 0 {
                continue;
            }
            let x = i64::from(self.origin[0]) + (at % width) as i64;
            let y = i64::from(self.origin[1]) + (at / width) as i64;
            let b = found.get_or_insert([x, y, x + 1, y + 1]);
            b[0] = b[0].min(x);
            b[1] = b[1].min(y);
            b[2] = b[2].max(x + 1);
            b[3] = b[3].max(y + 1);
        }
        found
    }
}

/// One elevation to compose (contract 12.2).
#[derive(Debug, Clone, Copy, Default)]
pub struct ElevationInput<'a> {
    /// 0 to 2.
    pub elevation: u8,
    /// The ground image; its depth and fade must be 0 everywhere.
    pub ground: Option<&'a Planes>,
    /// Static geometry over the ground.
    pub statics: Option<&'a Planes>,
    /// The finished elevation below (its colour only is read), for context
    /// where nothing is painted.
    pub lower: Option<&'a Planes>,
    /// What lies under the statics (its colour only; depth and fade must be
    /// 0 everywhere): the floor a faded wall shows (module notes, "The
    /// under-floor plane"). `None`: no under-floor plane, as before.
    pub under_floor: Option<&'a Planes>,
}

/// Composer options.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// 64, 128, 256 or 512.
    pub chunk_size: u16,
    /// Write the foreground fade plane.
    pub fade: bool,
    /// The light kept in lower-elevation context, 0 to 1 (linear light).
    pub lower_dim: f32,
    /// The chroma removed from lower-elevation context, 0 to 1.
    pub lower_desaturate: f32,
    /// Which objects the engine stops drawing on each painted elevation.
    pub suppression: Suppression,
    /// The lightness ceiling of lower-elevation context, an Oklab lightness
    /// in (0, 1]; 1 is off (module notes).
    pub lower_ceiling: f32,
    /// The contrast taken from lower-elevation context, 0 to 1.
    pub lower_contrast: f32,
    /// The cool shift of lower-elevation context, 0 to 1.
    pub lower_cool: f32,
    /// Write each elevation's composed under-floor plane as plane bit 3
    /// (`emit::backdrop::WriteOptions::underfloor_plane`). **Requires an
    /// engine that reads plane bit 3 (Engine Wave 2A.5); the pinned engine
    /// refuses the file.** Default off: [`compose`] still composes the
    /// under-floor plane ([`Composed::under_floor`]) and nothing of it is
    /// written.
    pub underfloor_plane: bool,
}

/// The contrast pivot of [`Options::lower_contrast`]: an Oklab lightness
/// of a dark middle grey.
pub const LOWER_PIVOT: f64 = 0.35;

/// The dials of the dim table (module notes): [`Options`]' `lower_*`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LowerTone {
    pub dim: f32,
    pub desaturate: f32,
    pub ceiling: f32,
    pub contrast: f32,
    pub cool: f32,
}

impl LowerTone {
    /// Today's table: `dim` and `desaturate` only.
    pub fn new(dim: f32, desaturate: f32) -> Self {
        LowerTone {
            dim,
            desaturate,
            ceiling: 1.0,
            contrast: 0.0,
            cool: 0.0,
        }
    }

    /// The dials of `options`.
    pub fn of(options: &Options) -> Self {
        LowerTone {
            dim: options.lower_dim,
            desaturate: options.lower_desaturate,
            ceiling: options.lower_ceiling,
            contrast: options.lower_contrast,
            cool: options.lower_cool,
        }
    }

    fn check(&self) -> Result<(), Error> {
        for (name, value) in [
            ("lower_dim", self.dim),
            ("lower_desaturate", self.desaturate),
            ("lower_contrast", self.contrast),
            ("lower_cool", self.cool),
        ] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(Error::Input(format!("{name} {value} is not in 0 to 1")));
            }
        }
        if !(self.ceiling.is_finite() && self.ceiling > 0.0 && self.ceiling <= 1.0) {
            return Err(Error::Input(format!(
                "lower_ceiling {} is not in (0, 1]",
                self.ceiling
            )));
        }
        Ok(())
    }

    /// Whether only `dim` and `desaturate` act (today's table).
    fn plain(&self) -> bool {
        self.ceiling >= 1.0 && self.contrast == 0.0 && self.cool == 0.0
    }

    /// The Oklab colour an entry of Oklab colour `lab` is mapped towards.
    pub fn target(&self, [l, a, b]: [f64; 3]) -> [f64; 3] {
        let light = f64::from(self.dim).cbrt();
        if self.plain() {
            let chroma = light * (1.0 - f64::from(self.desaturate));
            return [l * light, a * chroma, b * chroma];
        }
        let l1 = l * light;
        let c = f64::from(self.ceiling);
        let l2 = if c < 1.0 {
            l1 / (1.0 + (l1 / c).powi(4)).sqrt().sqrt()
        } else {
            l1
        };
        let l3 = LOWER_PIVOT + (l2 - LOWER_PIVOT) * (1.0 - f64::from(self.contrast));
        let l3 = l3.max(0.0);
        let chroma = if l > 1.0e-9 {
            (1.0 - f64::from(self.desaturate)) * l3 / l
        } else {
            light * (1.0 - f64::from(self.desaturate))
        };
        let cool = f64::from(self.cool) * l3;
        [l3, a * chroma - 0.01 * cool, b * chroma - 0.04 * cool]
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
            fade: true,
            lower_dim: 0.55,
            lower_desaturate: 0.25,
            suppression: Suppression::Walls,
            lower_ceiling: 1.0,
            lower_contrast: 0.0,
            lower_cool: 0.0,
            underfloor_plane: false,
        }
    }
}

/// What the composer refuses.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Planes, options or elevations that cannot be composed.
    #[error("backdrop: {0}")]
    Input(String),
    /// The palette file does not parse.
    #[error("backdrop palette: {0}")]
    Palette(#[from] vault_formats::ParseError),
    /// The writer refused (see `emit::backdrop::write`).
    #[error(transparent)]
    Emit(#[from] emit::EmitError),
}

/// One elevation composed: its cropped planes and pixel counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composed {
    pub elevation: u8,
    pub planes: Planes,
    /// Pixels the ground or the statics painted.
    pub own_pixels: u64,
    /// Pixels filled from the lower elevation.
    pub context_pixels: u64,
    /// Painted pixels with depth 1 or more.
    pub depth_pixels: u64,
    /// Pixels with the fade bit set (depth 1 or more).
    pub fade_pixels: u64,
    /// The under-floor colour per pixel of `planes` (module notes): the
    /// input's colour where the composed pixel stands upright (depth 1 or
    /// more), 0 elsewhere. Empty without [`ElevationInput::under_floor`].
    pub under_floor: Vec<u8>,
    /// Nonzero pixels of `under_floor`.
    pub under_floor_pixels: u64,
}

/// One written elevation in the [`Report`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationReport {
    pub elevation: u8,
    /// Map screen point of the image's top-left pixel.
    pub origin: [i32; 2],
    pub size: [u32; 2],
    pub origin_hex: i32,
    pub origin_px: [i32; 2],
    pub chunks_present: usize,
    pub chunks_total: usize,
    /// Decoded chunk payload bytes.
    pub raw_bytes: u64,
    /// Chunk file bytes as written.
    pub written_bytes: u64,
    /// Every painted pixel, context included.
    pub painted_pixels: u64,
    pub context_pixels: u64,
    pub depth_pixels: u64,
    pub fade_pixels: u64,
    /// Nonzero pixels of the composed under-floor plane
    /// ([`Composed::under_floor_pixels`]), whether plane bit 3 was written
    /// ([`Options::underfloor_plane`]), the nonzero pixels written (only
    /// under a foreground pixel) and the plane's decoded bytes.
    pub under_floor_pixels: u64,
    pub under_floor_written: bool,
    pub under_floor_written_pixels: u64,
    pub under_floor_bytes: u64,
}

/// What [`compose_and_write`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The map stem, lowercase.
    pub map: String,
    pub index_path: String,
    pub index_bytes: usize,
    pub palette_hash: u64,
    pub chunk_size: u16,
    /// Ascending by elevation.
    pub elevations: Vec<ElevationReport>,
    /// Elevations given with nothing painted, ascending.
    pub skipped: Vec<u8>,
}

impl Report {
    /// Chunk file bytes over every elevation.
    pub fn written_bytes(&self) -> u64 {
        self.elevations.iter().map(|e| e.written_bytes).sum()
    }

    /// The `map-report.md` section: deterministic, relative paths only.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "### Backdrop `{}`\n", self.map);
        let _ = writeln!(
            out,
            "`{}` ({} bytes), chunk size {}, zlib, palette hash `{:016x}`.\n",
            self.index_path, self.index_bytes, self.chunk_size, self.palette_hash
        );
        out.push_str(
            "| Elevation | Size | Origin | Origin hex / px | Chunks | Raw bytes | Written bytes \
             | Painted px | From below | Depth >= 1 | Fade |\n",
        );
        out.push_str("|---|---|---|---|---|---|---|---|---|---|---|\n");
        for e in &self.elevations {
            let _ = writeln!(
                out,
                "| {} | {} x {} | ({}, {}) | {} / ({}, {}) | {} / {} | {} | {} | {} | {} | {} | {} |",
                e.elevation,
                e.size[0],
                e.size[1],
                e.origin[0],
                e.origin[1],
                e.origin_hex,
                e.origin_px[0],
                e.origin_px[1],
                e.chunks_present,
                e.chunks_total,
                e.raw_bytes,
                e.written_bytes,
                e.painted_pixels,
                e.context_pixels,
                e.depth_pixels,
                e.fade_pixels
            );
        }
        let _ = writeln!(
            out,
            "\nTotal written: {} bytes of chunks.",
            self.written_bytes()
        );
        // Only with an under-floor plane, so that a report without one is
        // what it was.
        for e in self.elevations.iter().filter(|e| e.under_floor_pixels > 0) {
            let _ = writeln!(
                out,
                "Elevation {}: under-floor plane {} pixels composed; {}.",
                e.elevation,
                e.under_floor_pixels,
                if e.under_floor_written {
                    format!(
                        "written as plane bit 3 ({} pixels under faded paint, {} bytes decoded)",
                        e.under_floor_written_pixels, e.under_floor_bytes
                    )
                } else {
                    "not written (underfloor_plane off)".to_owned()
                }
            );
        }
        if !self.skipped.is_empty() {
            let list: Vec<String> = self.skipped.iter().map(u8::to_string).collect();
            let _ = writeln!(
                out,
                "Elevations with nothing painted (no backdrop): {}.",
                list.join(", ")
            );
        }
        out
    }
}

fn check_options(options: &Options) -> Result<(), Error> {
    LowerTone::of(options).check()
}

/// The 256-entry dim table of the module notes: index to index, 0 to 0,
/// 229 to 255 to themselves, every other index to a mapped entry 1 to 228.
/// Only `dim` and `desaturate` act; [`lower_table_with`] takes every dial.
pub fn lower_table(palette: &Palette, dim: f32, desaturate: f32) -> Result<[u8; 256], Error> {
    lower_table_with(palette, &LowerTone::new(dim, desaturate))
}

/// The dim table with every dial of [`LowerTone`] (module notes).
pub fn lower_table_with(palette: &Palette, tone: &LowerTone) -> Result<[u8; 256], Error> {
    tone.check()?;
    let display = palette.rgba8();
    let lab = |index: usize| {
        let [r, g, b, _] = display[index];
        quantize::oklab_from_rgb8([r, g, b])
    };
    let targets: Vec<(u8, [f64; 3])> = (1..=LAST_STATIC_INDEX)
        .filter(|index| palette.is_mapped(*index))
        .map(|index| (index, lab(usize::from(index))))
        .collect();
    if targets.is_empty() {
        return Err(Error::Input(
            "the palette maps none of entries 1 to 228".into(),
        ));
    }
    let mut table: [u8; 256] = std::array::from_fn(|i| i as u8);
    for (source, slot) in table
        .iter_mut()
        .enumerate()
        .take(usize::from(LAST_STATIC_INDEX) + 1)
        .skip(1)
    {
        let want = tone.target(lab(source));
        let mut best = (f64::INFINITY, targets[0].0);
        for (index, target) in &targets {
            let d = (0..3).map(|k| (want[k] - target[k]).powi(2)).sum::<f64>();
            if d < best.0 {
                best = (d, *index);
            }
        }
        *slot = best.1;
    }
    Ok(table)
}

/// The map screen union of two optional boxes.
fn union(a: Option<[i64; 4]>, b: Option<[i64; 4]>) -> Option<[i64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (a, b) => a.or(b),
    }
}

/// Visit every pixel of `source` inside the canvas box: `(canvas index,
/// source index)`.
fn each_overlap(source: &Planes, canvas: [i64; 4], mut visit: impl FnMut(usize, usize)) {
    let width = (canvas[2] - canvas[0]) as usize;
    let sx0 = i64::from(source.origin[0]);
    let sy0 = i64::from(source.origin[1]);
    let x0 = sx0.max(canvas[0]);
    let x1 = (sx0 + i64::from(source.width)).min(canvas[2]);
    let y0 = sy0.max(canvas[1]);
    let y1 = (sy0 + i64::from(source.height)).min(canvas[3]);
    for y in y0..y1 {
        for x in x0..x1 {
            let s = (y - sy0) as usize * source.width as usize + (x - sx0) as usize;
            let c = (y - canvas[1]) as usize * width + (x - canvas[0]) as usize;
            visit(c, s);
        }
    }
}

/// Compose one elevation (module notes). `table` is the dim table, needed
/// only when `input.lower` is given. `None` when the ground and statics
/// paint nothing.
pub fn compose(
    input: &ElevationInput,
    table: Option<&[u8; 256]>,
    options: &Options,
) -> Result<Option<Composed>, Error> {
    let name = |part: &str| format!("elevation {} {part}", input.elevation);
    if input.elevation > 2 {
        return Err(Error::Input(format!(
            "elevation {} is not 0 to 2",
            input.elevation
        )));
    }
    check_options(options)?;
    if let Some(ground) = input.ground {
        ground.check(&name("ground"))?;
        if ground.depth.iter().any(|d| *d != 0) || ground.fade.iter().any(|f| *f != 0) {
            return Err(Error::Input(format!(
                "{}: the ground is depth 0 and fade 0 everywhere",
                name("ground")
            )));
        }
    }
    if let Some(statics) = input.statics {
        statics.check(&name("statics"))?;
    }
    if let Some(lower) = input.lower {
        lower.check(&name("lower"))?;
    }
    if let Some(under) = input.under_floor {
        under.check(&name("under-floor"))?;
        if under.depth.iter().any(|d| *d != 0) || under.fade.iter().any(|f| *f != 0) {
            return Err(Error::Input(format!(
                "{}: the under-floor plane is depth 0 and fade 0 everywhere",
                name("under-floor")
            )));
        }
    }
    let own = union(
        input.ground.and_then(Planes::painted_box),
        input.statics.and_then(Planes::painted_box),
    );
    let Some(own) = own else {
        return Ok(None);
    };
    let lower = match (input.lower, table) {
        (Some(lower), Some(table)) => Some((lower, table)),
        (Some(_), None) => {
            return Err(Error::Input(format!(
                "{}: a lower elevation needs the dim table",
                name("lower")
            )));
        }
        (None, _) => None,
    };
    let canvas = union(
        Some(own),
        lower.and_then(|(planes, _)| planes.painted_box()),
    )
    .expect("the own box exists");
    let size = [canvas[2] - canvas[0], canvas[3] - canvas[1]];
    if size.iter().any(|s| *s > i64::from(MAX_DIMENSION)) {
        return Err(Error::Input(format!(
            "elevation {}: the painted area is {} by {} pixels, above {MAX_DIMENSION}",
            input.elevation, size[0], size[1]
        )));
    }
    let (width, height) = (size[0] as u32, size[1] as u32);
    let origin = [canvas[0] as i32, canvas[1] as i32];
    let mut out = Planes::blank(origin, width, height);
    if let Some(ground) = input.ground {
        each_overlap(ground, canvas, |c, s| {
            if ground.colour[s] != 0 {
                out.colour[c] = ground.colour[s];
            }
        });
    }
    if let Some(statics) = input.statics {
        each_overlap(statics, canvas, |c, s| {
            if statics.colour[s] != 0 {
                let depth = statics.depth_at(s);
                out.colour[c] = statics.colour[s];
                out.depth[c] = depth;
                out.fade[c] = u8::from(options.fade && depth >= 1 && statics.fade_at(s));
            }
        });
    }
    let own_pixels = out.colour.iter().filter(|c| **c != 0).count() as u64;
    let mut context_pixels = 0u64;
    if let Some((lower, table)) = lower {
        each_overlap(lower, canvas, |c, s| {
            let colour = lower.colour[s];
            if out.colour[c] == 0 && colour != 0 {
                out.colour[c] = table[usize::from(colour)];
                context_pixels += 1;
            }
        });
    }
    // The under-floor colour under upright pixels only: under a floor pixel
    // it is the floor itself, and context from below is floor too.
    let mut under_floor = Vec::new();
    if let Some(under) = input.under_floor {
        under_floor = vec![0u8; out.colour.len()];
        each_overlap(under, canvas, |c, s| {
            if out.depth[c] >= 1 {
                under_floor[c] = under.colour[s];
            }
        });
    }
    let under_floor_pixels = under_floor.iter().filter(|u| **u != 0).count() as u64;
    let depth_pixels = out.depth.iter().filter(|d| **d >= 1).count() as u64;
    let fade_pixels = out.fade.iter().filter(|f| **f != 0).count() as u64;
    if !out.fade.iter().any(|f| *f != 0) {
        out.fade.clear();
    }
    if depth_pixels == 0 {
        out.depth.clear();
    }
    Ok(Some(Composed {
        elevation: input.elevation,
        planes: out,
        own_pixels,
        context_pixels,
        depth_pixels,
        fade_pixels,
        under_floor,
        under_floor_pixels,
    }))
}

/// Compose every elevation and write `maps/<map_stem>.bkd` and its chunks
/// into `layer` (contract 12.2). `palette_file` is the bytes of the palette
/// the colour indexes were made for (`color.pal`); its hash goes in the
/// index. Elevations are given in any order, each at most once; an
/// elevation with nothing painted is skipped and listed in
/// [`Report::skipped`]. Refused, with the layer unchanged: bad planes or
/// options, a palette that does not parse, every elevation empty, and
/// whatever `emit::backdrop::write` refuses.
///
/// `lower` is used as given; to stack storeys, [`compose`] the lower
/// elevation first and pass its [`Composed::planes`].
pub fn compose_and_write(
    layer: &mut ModLayer,
    map_stem: &str,
    palette_file: &[u8],
    elevations: &[ElevationInput],
    options: &Options,
) -> Result<Report, Error> {
    check_options(options)?;
    let palette = Palette::parse(palette_file)?;
    let mut order: Vec<&ElevationInput> = elevations.iter().collect();
    order.sort_by_key(|e| e.elevation);
    if let Some(pair) = order
        .windows(2)
        .find(|pair| pair[0].elevation == pair[1].elevation)
    {
        return Err(Error::Input(format!(
            "elevation {} is given twice",
            pair[0].elevation
        )));
    }
    let table = if order.iter().any(|e| e.lower.is_some()) {
        Some(lower_table_with(&palette, &LowerTone::of(options))?)
    } else {
        None
    };
    let mut composed = Vec::new();
    let mut skipped = Vec::new();
    for input in order {
        match compose(input, table.as_ref(), options)? {
            Some(done) => composed.push(done),
            None => skipped.push(input.elevation),
        }
    }
    if composed.is_empty() {
        return Err(Error::Input(format!(
            "map {map_stem}: no elevation paints anything"
        )));
    }
    let planes: Vec<ElevationPlanes> = composed
        .iter()
        .map(|c| ElevationPlanes {
            elevation: c.elevation,
            origin: c.planes.origin,
            width: c.planes.width,
            height: c.planes.height,
            colour: &c.planes.colour,
            depth: &c.planes.depth,
            fade: &c.planes.fade,
            suppress: options.suppression.clone(),
            under_floor: if options.underfloor_plane {
                &c.under_floor
            } else {
                &[]
            },
        })
        .collect();
    let stats = emit::backdrop::write_with(
        layer,
        map_stem,
        options.chunk_size,
        palette_file,
        &planes,
        &emit::backdrop::WriteOptions {
            underfloor_plane: options.underfloor_plane,
        },
    )?;
    let elevations = composed
        .iter()
        .zip(&stats.elevations)
        .map(|(c, s)| ElevationReport {
            elevation: c.elevation,
            origin: c.planes.origin,
            size: s.size,
            origin_hex: s.origin_hex,
            origin_px: s.origin_px,
            chunks_present: s.chunks_present,
            chunks_total: s.chunks_total,
            raw_bytes: s.raw_bytes,
            written_bytes: s.written_bytes,
            painted_pixels: c.own_pixels + c.context_pixels,
            context_pixels: c.context_pixels,
            depth_pixels: c.depth_pixels,
            fade_pixels: c.fade_pixels,
            under_floor_pixels: c.under_floor_pixels,
            under_floor_written: s.under_floor,
            under_floor_written_pixels: s.under_floor_pixels,
            under_floor_bytes: s.under_floor_bytes,
        })
        .collect();
    Ok(Report {
        map: map_stem.to_ascii_lowercase(),
        index_path: stats.index_path,
        index_bytes: stats.index_bytes,
        palette_hash: stats.palette_hash,
        chunk_size: stats.chunk_size,
        elevations,
        skipped,
    })
}

#[cfg(test)]
mod tests;
