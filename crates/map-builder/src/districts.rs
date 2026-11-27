//! District sub-maps (contracts 12.3): one source map split into two or
//! more linked maps, each fitted to the engine's view border.
//!
//! # Why
//!
//! The engine's camera centres only on the middle of the 200 by 200 grid
//! ([`crate::inside_view_border`]: mirrored columns 44 to 154, rows 45 to
//! 154). A dense town at about 56 source units per hex is wider than that
//! box, so it is built as several maps ("districts") from the same source,
//! each with its own window, joined by exit grids where walkable ground
//! crosses from one to the next.
//!
//! # The API (what the caller computes and calls)
//!
//! Everything is plain data; the builder never reads the converter.
//!
//! 1. **A whole pass.** The caller computes the source's walkable hexes per
//!    elevation once, on a "whole" map whose window covers the source at
//!    any spacing that fits the 200 by 200 grid (`walk::verdicts` or
//!    `walk::standable_hexes` with that map's options and levels), and
//!    turns them into points: [`WalkSamples::from_masks`] (the hex centres,
//!    in the map's source space, that is after `world_yaw_deg`).
//! 2. **The split.** [`plan_split`] with a [`SplitRequest`]: the samples,
//!    the [`SplitSpec`] (`auto:N`, or one polygon per district in source
//!    coordinates *before* the yaw, which [`DistrictSplit::from_polygons`]
//!    turns with the same `mir::WorldYaw` the cells were turned with), the
//!    projection the district maps are built at (the target spacing) and a
//!    reference window centre. It returns a [`SplitPlan`]: the shared
//!    [`DistrictSplit`] (the regions), and per district the fitted
//!    [`DistrictPlan::window`] (all of its walkable samples inside the view
//!    border; the windows of one split differ by whole hex-lattice steps, so
//!    their hexes coincide in source space). It refuses, with
//!    [`BuildError::Input`], a split that strands walkable ground (a sample
//!    no region holds), leaves a district without walkable ground, or a
//!    district that does not fit the border.
//! 3. **The maps.** One [`crate::MapInput`] per district, built from the
//!    same cells, sampler and level split as the whole source (the same
//!    [`crate::ExteriorLevel`]s on every district, so elevation `e` is the
//!    same surface everywhere), with the district's window and
//!    `BuildOptions::district = Some(plan.build(k))` ([`DistrictBuild`]).
//!    The slicer, terrain and backdrop runs of a district take the same
//!    window; they may limit themselves to [`district_masks`]'s `context`
//!    (the region plus the margin). Each district's critters may be all of
//!    the source's (the builder places only those whose position the
//!    district owns) or, better, only its own ([`DistrictSplit::owner_of`]).
//!    Stairs of a level split are made for the whole source and moved to
//!    the district owning each landing with [`assign_stairs`].
//! 4. **The layer.** [`crate::build_layer`] finds the districts of one split
//!    by [`DistrictSplit::name`], and adds the seams itself (below). The
//!    report is [`crate::BuiltMap::district`] ([`DistrictReport`]).
//!
//! # What a district map is
//!
//! - **Ownership.** A hex is owned when its centre's source point lies in
//!   the district's region (the first region of [`DistrictSplit::regions`]
//!   holding it, so a walkable hex belongs to exactly one district) and
//!   inside the view border. Only owned hexes can be walkable; passages
//!   never open another hex. Owned walkable ground outside the border is
//!   clipped and counted ([`DistrictReport::clipped`]); more than
//!   [`DistrictBuild::max_clipped`] hexes is an error.
//! - **Context.** Hexes within [`DistrictSplit::margin_hexes`] steps of the
//!   owned hexes keep their floor and their scenery and wall placements,
//!   not walkable (the sealing border closes them off); floor squares
//!   beyond it get the blank tile and placements beyond it are dropped.
//! - **References.** A placement whose reference's position (in the cells,
//!   else its hex) the district owns is placed and listed in
//!   [`crate::BuiltMap::objects`]. Another district's door, container or
//!   item, or a reference in [`crate::BuildOptions::interactive`],
//!   [`crate::BuildOptions::hidden`] or [`DistrictBuild::exclusive`], is
//!   dropped; its other placements are context only, drawn and never
//!   listed, so the placement index names each reference on one map. A
//!   critter is placed only by the district owning its position.
//! - **Seams.** An owned walkable hex next to a hex another district owns
//!   and would walk is a seam grid ([`crate::LinkKind::Seam`]), unless a
//!   door or a door's grid takes it. A seam's grids are cut into crossings
//!   of at most [`SEAM_CHUNK`] neighbouring hexes; each leads to the same
//!   elevation of the other district's map, onto the walkable hex there
//!   nearest the crossing's own source point that is no exit grid and is 2
//!   or more steps from that map's seam grids (`exits::RETURN_RADIUS` at
//!   most), so a crossing never bounces. Every crossing must have a seam on
//!   the other side leading back within [`SEAM_RETURN_REACH`] steps of its
//!   arrival: a one-way crossing, a crossing with no arrival, or a seam
//!   into a district or elevation the layer lacks is refused.
//! - **Everything else** (door links and stub maps, stairs and levels,
//!   occupied perches, closing the unreached through the seams,
//!   `prune_dead_end_stairs`, which counts a seam as a way out) runs per
//!   district map as on any map of a layer. A teleport door whose arrival
//!   point lies in a split source leads to the district owning it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use foundry_render::Projection;
use mir::{MapWindow, WorldYaw};

use crate::walk::{Frame, HEXES, neighbours};
use crate::{BuildError, StairLink, inside_view_border};

/// The default of [`DistrictSplit::margin_hexes`].
pub const DEFAULT_MARGIN_HEXES: i32 = 8;
/// The default of [`SplitRequest::min_share`]: each side of an `auto` cut
/// keeps at least this share of the walkable samples it cuts.
pub const MIN_SHARE: f64 = 0.30;
/// The most neighbouring seam grid hexes that share one arrival.
pub const SEAM_CHUNK: usize = 3;
/// How far (hex steps) from a crossing's arrival a seam must lead back.
pub const SEAM_RETURN_REACH: i32 = 2 * crate::exits::RETURN_RADIUS;
/// Cut directions an `auto` split tries: every 5 degrees of a half turn.
pub const AUTO_ANGLES: usize = 36;

/// Spans (hexes) a district's samples may cover and still fit the border:
/// 111 mirrored columns and 110 rows, less a hex for the rounding of a
/// point to its hex.
const FIT_COLUMNS: f64 = 109.0;
const FIT_ROWS: f64 = 108.0;
/// The border's centre, mirrored column and row.
const BORDER_CENTRE: [f64; 2] = [99.0, 99.5];

/// The points `p` with `normal · p >= offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HalfPlane {
    pub normal: [f64; 2],
    pub offset: f64,
}

impl HalfPlane {
    pub fn contains(&self, p: [f64; 2]) -> bool {
        self.normal[0] * p[0] + self.normal[1] * p[1] >= self.offset
    }
}

/// One district's region of the source's ground plane, in the map's source
/// space (after the yaw).
#[derive(Debug, Clone, PartialEq)]
pub enum Region {
    /// A polygon, corners in order (either sense), even-odd rule.
    Polygon(Vec<[f64; 2]>),
    /// The intersection of half-planes: a cell of an `auto` split.
    HalfPlanes(Vec<HalfPlane>),
    /// Everything; as the last region, whatever no other region holds.
    Rest,
}

impl Region {
    pub fn contains(&self, p: [f64; 2]) -> bool {
        match self {
            Self::Polygon(corners) => in_polygon(corners, p),
            Self::HalfPlanes(planes) => planes.iter().all(|h| h.contains(p)),
            Self::Rest => true,
        }
    }
}

fn in_polygon(corners: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let n = corners.len();
    for i in 0..n {
        let a = corners[i];
        let b = corners[(i + 1) % n];
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// How one source is split: the regions every district map of it shares.
#[derive(Debug, Clone, PartialEq)]
pub struct DistrictSplit {
    /// Names the split: the district maps of one source carry the same
    /// name (the source map's stem is a good one), and [`crate::build_layer`]
    /// links exactly those.
    pub name: String,
    /// District `k`'s region is `regions[k]`; a point belongs to the first
    /// region holding it.
    pub regions: Vec<Region>,
    /// Hexes of context kept around each district's owned hexes (module
    /// notes). Default [`DEFAULT_MARGIN_HEXES`].
    pub margin_hexes: i32,
}

impl DistrictSplit {
    /// A split of `regions` (checked: two or more, [`Region::Rest`] only
    /// last, polygons of three or more finite corners, half-planes finite,
    /// margin not negative).
    pub fn new(
        name: impl Into<String>,
        regions: Vec<Region>,
        margin_hexes: i32,
    ) -> Result<Self, BuildError> {
        let name = name.into();
        if regions.len() < 2 {
            return Err(BuildError::Input(format!(
                "district split {name}: {} region(s); a split has two or more",
                regions.len()
            )));
        }
        if margin_hexes < 0 {
            return Err(BuildError::Input(format!(
                "district split {name}: margin {margin_hexes} is negative"
            )));
        }
        let finite = |p: &[f64; 2]| p[0].is_finite() && p[1].is_finite();
        for (k, region) in regions.iter().enumerate() {
            let fine = match region {
                Region::Polygon(c) => c.len() >= 3 && c.iter().all(finite),
                Region::HalfPlanes(h) => {
                    h.iter().all(|h| finite(&h.normal) && h.offset.is_finite())
                }
                Region::Rest => k + 1 == regions.len(),
            };
            if !fine {
                return Err(BuildError::Input(format!(
                    "district split {name}: region {k} is malformed (a polygon needs three or \
                     more finite corners; only the last region may be the rest)"
                )));
            }
        }
        Ok(Self {
            name,
            regions,
            margin_hexes,
        })
    }

    /// Polygons in source coordinates **before** the map's yaw, turned by
    /// `yaw` (the `world_yaw_deg` the cells were turned with); `None` is
    /// the rest, allowed as the last only.
    pub fn from_polygons(
        name: impl Into<String>,
        polygons: &[Option<Vec<[f64; 2]>>],
        yaw: &WorldYaw,
        margin_hexes: i32,
    ) -> Result<Self, BuildError> {
        let regions = polygons
            .iter()
            .map(|p| match p {
                Some(corners) => {
                    Region::Polygon(corners.iter().map(|c| yaw.apply_xy64(c[0], c[1])).collect())
                }
                None => Region::Rest,
            })
            .collect();
        Self::new(name, regions, margin_hexes)
    }

    /// The district owning source point `p` (after the yaw): the first
    /// region holding it.
    pub fn owner_of(&self, p: [f64; 2]) -> Option<usize> {
        self.regions.iter().position(|r| r.contains(p))
    }

    /// How many districts.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    /// Always false: a split has two or more districts.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

/// What makes a map one district ([`crate::BuildOptions::district`]).
#[derive(Debug, Clone, PartialEq)]
pub struct DistrictBuild {
    pub split: Arc<DistrictSplit>,
    /// Which district this map is.
    pub index: usize,
    /// References placed only on the district owning them and never as
    /// context: the references the placement index lists (enable-group
    /// members, linked references, references scripts or quests name)
    /// beyond the doors, containers, items, interactive and hidden ones the
    /// builder keeps exclusive already. Default empty.
    pub exclusive: BTreeSet<String>,
    /// Owned walkable hexes the view border may clip before the build
    /// fails (module notes). Default 0.
    pub max_clipped: usize,
}

impl DistrictBuild {
    pub fn new(split: Arc<DistrictSplit>, index: usize) -> Self {
        Self {
            split,
            index,
            exclusive: BTreeSet::new(),
            max_clipped: 0,
        }
    }
}

/// A district's hexes on its map ([`district_masks`]), 40,000 entries each.
#[derive(Debug, Clone, PartialEq)]
pub struct DistrictMasks {
    /// The district owning each hex centre's source point.
    pub owner: Vec<Option<usize>>,
    /// Owned by this district and inside the view border.
    pub owned: Vec<bool>,
    /// Within the margin of an owned hex (owned hexes included): what the
    /// map draws.
    pub context: Vec<bool>,
}

/// The source point of a hex centre on `frame`.
pub fn hex_source(frame: &Frame, hex: i32) -> Option<[f64; 2]> {
    frame.hex_centre_tile(hex).map(|t| frame.source_of_tile(t))
}

/// Ownership and context of district `index` on a map laid out as `frame`.
pub fn district_masks(frame: &Frame, split: &DistrictSplit, index: usize) -> DistrictMasks {
    let owner: Vec<Option<usize>> = (0..HEXES as i32)
        .map(|h| hex_source(frame, h).and_then(|p| split.owner_of(p)))
        .collect();
    let owned: Vec<bool> = (0..HEXES)
        .map(|h| owner[h] == Some(index) && inside_view_border(h as i32))
        .collect();
    let mut steps = vec![i32::MAX; HEXES];
    let mut queue = VecDeque::new();
    for h in 0..HEXES {
        if owned[h] {
            steps[h] = 0;
            queue.push_back(h as i32);
        }
    }
    while let Some(h) = queue.pop_front() {
        let next = steps[h as usize] + 1;
        if next > split.margin_hexes {
            continue;
        }
        for n in neighbours(h) {
            if steps[n as usize] > next {
                steps[n as usize] = next;
                queue.push_back(n);
            }
        }
    }
    let context = steps.iter().map(|s| *s != i32::MAX).collect();
    DistrictMasks {
        owner,
        owned,
        context,
    }
}

/// The walkable ground of a source as points (module notes, step 1).
#[derive(Debug, Clone, PartialEq)]
pub struct WalkSamples {
    /// Source units between neighbouring samples (the whole map's hex
    /// spacing).
    pub spacing: f64,
    /// Per elevation, the walkable points, in the map's source space.
    pub elevations: Vec<Vec<[f64; 2]>>,
}

impl WalkSamples {
    /// The centres of the walkable hexes of `masks` (40,000 entries per
    /// elevation) on a map laid out as `frame`.
    pub fn from_masks(frame: &Frame, masks: &[Vec<bool>]) -> Self {
        let centre = 100 * 200 + 100;
        let spacing = match (hex_source(frame, centre), hex_source(frame, centre + 200)) {
            (Some(a), Some(b)) => (a[0] - b[0]).hypot(a[1] - b[1]),
            _ => 0.0,
        };
        let elevations = masks
            .iter()
            .map(|mask| {
                (0..HEXES as i32)
                    .filter(|h| mask.get(*h as usize).copied().unwrap_or(false))
                    .filter_map(|h| hex_source(frame, h))
                    .collect()
            })
            .collect();
        Self {
            spacing,
            elevations,
        }
    }
}

/// How a source is to be split.
#[derive(Debug, Clone, PartialEq)]
pub enum SplitSpec {
    /// `auto:N`: N-1 straight cuts (module notes of [`plan_split`]).
    Auto(usize),
    /// One polygon per district, source coordinates before the yaw; `None`
    /// (the last only) is the rest.
    Polygons(Vec<Option<Vec<[f64; 2]>>>),
}

impl SplitSpec {
    /// Reads `auto:N` (N from 2 to 9).
    pub fn parse_auto(text: &str) -> Result<Self, BuildError> {
        let n = text
            .strip_prefix("auto:")
            .and_then(|n| n.trim().parse::<usize>().ok())
            .filter(|n| (2..=9).contains(n))
            .ok_or_else(|| {
                BuildError::Input(format!(
                    "split {text:?}: write auto:N with N from 2 to 9, or give polygons"
                ))
            })?;
        Ok(Self::Auto(n))
    }
}

/// Everything [`plan_split`] reads.
pub struct SplitRequest<'a> {
    /// [`DistrictSplit::name`].
    pub name: &'a str,
    pub spec: &'a SplitSpec,
    pub samples: &'a WalkSamples,
    /// The projection the district maps are built at (their spacing).
    pub projection: &'a Projection,
    /// The yaw the polygons are turned by (ignored for `auto`).
    pub yaw: &'a WorldYaw,
    /// A reference window centre (the whole map's); every district window
    /// is this one moved by whole lattice steps.
    pub centre: [f32; 2],
    /// [`DistrictSplit::margin_hexes`].
    pub margin_hexes: i32,
    /// [`MIN_SHARE`] by default.
    pub min_share: f64,
}

/// One cut of an `auto` split.
#[derive(Debug, Clone, PartialEq)]
pub struct CutReport {
    /// The line `normal · p = offset` (source space) and its direction.
    pub normal: [f64; 2],
    pub offset: f64,
    pub angle_deg: f64,
    /// Walkable samples within half a spacing of the line (every
    /// elevation): the hexes on the cut.
    pub on_cut: usize,
    /// Samples on each side.
    pub sides: [usize; 2],
}

/// One district of a [`SplitPlan`].
#[derive(Debug, Clone, PartialEq)]
pub struct DistrictPlan {
    pub index: usize,
    /// The district map's window: its walkable samples inside the view
    /// border.
    pub window: MapWindow,
    /// Walkable samples owned, in all and per elevation, and their share.
    pub samples: usize,
    pub per_elevation: Vec<usize>,
    pub share: f64,
    /// The samples' extent in hexes: mirrored columns and rows.
    pub extent_hexes: [f64; 2],
    /// Samples off the border with `window` (0: a split is refused
    /// otherwise).
    pub outside: usize,
}

/// What [`plan_split`] decided.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitPlan {
    pub split: Arc<DistrictSplit>,
    pub districts: Vec<DistrictPlan>,
    /// The cuts of an `auto` split, in the order made.
    pub cuts: Vec<CutReport>,
    /// Samples more than one polygon holds (each counted for the first).
    pub overlaps: usize,
}

impl SplitPlan {
    /// District `index`'s [`DistrictBuild`].
    pub fn build(&self, index: usize) -> DistrictBuild {
        DistrictBuild::new(self.split.clone(), index)
    }

    /// Plain-language lines for a report.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "split {}: {} districts, margin {} hexes",
            self.split.name,
            self.districts.len(),
            self.split.margin_hexes
        )];
        for cut in &self.cuts {
            lines.push(format!(
                "cut at {:.0} degrees, offset {:.0}: {} walkable hexes on it, {} and {} on its sides",
                cut.angle_deg, cut.offset, cut.on_cut, cut.sides[0], cut.sides[1]
            ));
        }
        if self.overlaps > 0 {
            lines.push(format!(
                "{} walkable hexes lie in more than one polygon (each goes to the first)",
                self.overlaps
            ));
        }
        for d in &self.districts {
            lines.push(format!(
                "district {}: {} walkable hexes ({:.0} %), {:.0} by {:.0} hexes, window centre \
                 ({:.0}, {:.0})",
                d.index,
                d.samples,
                100.0 * d.share,
                d.extent_hexes[0],
                d.extent_hexes[1],
                d.window.x_west + d.window.size * 0.5,
                d.window.y_north - d.window.size * 0.5
            ));
        }
        lines
    }
}

/// A sample: its point, its fractional (mirrored column, row) under the
/// reference window, and its elevation.
#[derive(Debug, Clone, Copy)]
struct Sample {
    p: [f64; 2],
    hr: [f64; 2],
    e: usize,
}

/// Fractional mirrored column and row of a map screen point (the inverse of
/// `HexGrid::hex_center` without its column parity).
fn hex_coordinates(screen: [f64; 2]) -> [f64; 2] {
    let (x, y) = (screen[0] - 16.0, screen[1] - 8.0);
    [(3.0 * x - 4.0 * y) / 96.0, (x + 4.0 * y) / 64.0]
}

fn reference_frame(projection: &Projection, centre: [f32; 2]) -> Result<Frame, BuildError> {
    Frame::new(
        &MapWindow::from_center(centre, projection.tile_units()),
        projection,
    )
}

fn hr_of(frame: &Frame, p: [f64; 2]) -> [f64; 2] {
    hex_coordinates(frame.screen_of_tile(frame.tile_of_source(p[0], p[1])))
}

#[derive(Debug, Clone, Copy)]
struct Span {
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Span {
    const EMPTY: Self = Self {
        lo: [f64::INFINITY; 2],
        hi: [f64::NEG_INFINITY; 2],
    };
    fn add(mut self, hr: [f64; 2]) -> Self {
        for k in 0..2 {
            self.lo[k] = self.lo[k].min(hr[k]);
            self.hi[k] = self.hi[k].max(hr[k]);
        }
        self
    }
    fn size(&self) -> [f64; 2] {
        [
            (self.hi[0] - self.lo[0]).max(0.0),
            (self.hi[1] - self.lo[1]).max(0.0),
        ]
    }
    fn fits(&self) -> bool {
        let s = self.size();
        s[0] <= FIT_COLUMNS && s[1] <= FIT_ROWS
    }
}

fn span(samples: &[Sample], members: impl Iterator<Item = usize>) -> Span {
    members.fold(Span::EMPTY, |s, i| s.add(samples[i].hr))
}

/// The window, moved from `centre` by whole lattice steps, that puts the
/// most of `points` inside the view border, and how many stay outside.
pub fn fit_window(
    projection: &Projection,
    points: &[[f64; 2]],
    centre: [f32; 2],
) -> Result<(MapWindow, usize), BuildError> {
    let frame = reference_frame(projection, centre)?;
    let mut s = Span::EMPTY;
    for p in points {
        s = s.add(hr_of(&frame, *p));
    }
    if points.is_empty() {
        return Ok((MapWindow::from_center(centre, projection.tile_units()), 0));
    }
    let want = [
        BORDER_CENTRE[0] - (s.lo[0] + s.hi[0]) / 2.0,
        BORDER_CENTRE[1] - (s.lo[1] + s.hi[1]) / 2.0,
    ];
    // Columns move in pairs (a column pair is one lattice step), rows by one.
    let base = [2.0 * (want[0] / 2.0).round(), want[1].round()];
    let origin = frame.source_of_tile([0.0, 0.0]);
    let window_for = |dh: f64, dr: f64| {
        let screen = [24.0 * dh + 16.0 * dr, -6.0 * dh + 12.0 * dr];
        let moved = frame.source_of_tile(frame.tile_of_screen(screen));
        let c = [
            f64::from(centre[0]) - (moved[0] - origin[0]),
            f64::from(centre[1]) - (moved[1] - origin[1]),
        ];
        MapWindow::from_center([c[0] as f32, c[1] as f32], projection.tile_units())
    };
    let mut best: Option<(usize, MapWindow)> = None;
    for (dh, dr) in [
        (0.0, 0.0),
        (0.0, -1.0),
        (0.0, 1.0),
        (-2.0, 0.0),
        (2.0, 0.0),
        (-2.0, -1.0),
        (-2.0, 1.0),
        (2.0, -1.0),
        (2.0, 1.0),
    ] {
        let window = window_for(base[0] + dh, base[1] + dr);
        let frame = Frame::new(&window, projection)?;
        let outside = points
            .iter()
            .filter(|p| {
                frame
                    .hex_of_source(p[0], p[1])
                    .is_none_or(|h| !inside_view_border(h))
            })
            .count();
        if best.as_ref().is_none_or(|(o, _)| outside < *o) {
            best = Some((outside, window));
        }
        if outside == 0 {
            break;
        }
    }
    let (outside, window) = best.expect("a candidate");
    Ok((window, outside))
}

/// The best straight cut of `members` (module notes of [`plan_split`]):
/// `(normal, offset, angle, on_cut, unfit sides)`.
fn best_cut(
    samples: &[Sample],
    members: &[usize],
    spacing: f64,
    min_share: f64,
) -> Option<([f64; 2], f64, f64, usize, usize)> {
    let n = members.len();
    let lo = ((min_share * n as f64).ceil() as usize).max(1);
    if 2 * lo > n {
        return None;
    }
    let half = (spacing / 2.0).max(1e-6);
    // (unfit sides, on the cut, imbalance, direction, offset step).
    type Key = (usize, usize, usize, usize, usize);
    let mut best: Option<(Key, [f64; 2], f64, f64)> = None;
    for k in 0..AUTO_ANGLES {
        let angle = k as f64 * 180.0 / AUTO_ANGLES as f64;
        let (sin, cos) = angle.to_radians().sin_cos();
        let normal = [cos, sin];
        let mut v: Vec<(f64, usize)> = members
            .iter()
            .map(|&i| (normal[0] * samples[i].p[0] + normal[1] * samples[i].p[1], i))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut prefix = Vec::with_capacity(n);
        let mut s = Span::EMPTY;
        for (_, i) in &v {
            s = s.add(samples[*i].hr);
            prefix.push(s);
        }
        let mut suffix = vec![Span::EMPTY; n + 1];
        for j in (0..n).rev() {
            suffix[j] = suffix[j + 1].add(samples[v[j].1].hr);
        }
        let values: Vec<f64> = v.iter().map(|x| x.0).collect();
        let start = values[lo - 1];
        let end = values[n - lo];
        let mut j = 1usize;
        loop {
            let c = start + j as f64 * half;
            if c > end + 1e-9 {
                break;
            }
            let below = values.partition_point(|x| *x <= c);
            if below >= lo && below <= n - lo {
                let on = values.partition_point(|x| *x <= c + half)
                    - values.partition_point(|x| *x < c - half);
                let unfit =
                    usize::from(!prefix[below - 1].fits()) + usize::from(!suffix[below].fits());
                let imbalance = below.abs_diff(n / 2);
                let key = (unfit, on, imbalance, k, j);
                if best.as_ref().is_none_or(|(b, ..)| key < *b) {
                    best = Some((key, normal, c, angle));
                }
            }
            j += 1;
        }
    }
    best.map(|(key, normal, c, angle)| (normal, c, angle, key.1, key.0))
}

/// Splits a source (module notes, step 2).
///
/// **`auto:N`** makes N-1 straight cuts, one at a time. Each cut divides
/// one district: the one whose samples do not fit the view border yet,
/// else the one with the most samples (ties to the lower index). Among
/// lines in [`AUTO_ANGLES`] directions, offsets every half spacing, that
/// keep at least [`SplitRequest::min_share`] of the district's samples on
/// each side, it takes the one leaving the fewest sides that do not fit,
/// then the fewest walkable samples within half a spacing of the line (the
/// choke point: a ramp, a gate, a corridor), then the most even sides, then
/// the lowest direction and offset. The districts are then numbered by the
/// centroid of their samples, west to east, then north to south.
///
/// **Polygons** are the regions as given, turned by [`SplitRequest::yaw`].
///
/// Either way every sample must have an owner, every district some
/// samples, and every district's samples must fit the border at the
/// request's projection; otherwise the split is refused.
pub fn plan_split(request: &SplitRequest) -> Result<SplitPlan, BuildError> {
    let name = request.name;
    let frame = reference_frame(request.projection, request.centre)?;
    let samples: Vec<Sample> = request
        .samples
        .elevations
        .iter()
        .enumerate()
        .flat_map(|(e, points)| points.iter().map(move |p| (e, *p)))
        .filter(|(_, p)| p[0].is_finite() && p[1].is_finite())
        .map(|(e, p)| Sample {
            p,
            hr: hr_of(&frame, p),
            e,
        })
        .collect();
    if samples.is_empty() {
        return Err(BuildError::Input(format!(
            "district split {name}: the source has no walkable ground to split"
        )));
    }
    let mut cuts = Vec::new();
    let mut overlaps = 0;
    let split = match request.spec {
        SplitSpec::Polygons(polygons) => {
            let split =
                DistrictSplit::from_polygons(name, polygons, request.yaw, request.margin_hexes)?;
            overlaps = samples
                .iter()
                .filter(|s| {
                    split
                        .regions
                        .iter()
                        .filter(|r| !matches!(r, Region::Rest) && r.contains(s.p))
                        .count()
                        > 1
                })
                .count();
            split
        }
        SplitSpec::Auto(count) => {
            if *count < 2 {
                return Err(BuildError::Input(format!(
                    "district split {name}: auto:{count}; a split has two or more districts"
                )));
            }
            let mut regions: Vec<(Vec<HalfPlane>, Vec<usize>)> =
                vec![(Vec::new(), (0..samples.len()).collect())];
            for _ in 1..*count {
                let pick = (0..regions.len())
                    .max_by(|a, b| {
                        let key = |r: usize| {
                            let members = &regions[r].1;
                            (
                                !span(&samples, members.iter().copied()).fits(),
                                members.len(),
                            )
                        };
                        key(*a).cmp(&key(*b)).then(b.cmp(a))
                    })
                    .expect("a region");
                let (planes, members) = regions[pick].clone();
                let Some((normal, offset, angle, on_cut, _)) = best_cut(
                    &samples,
                    &members,
                    request.samples.spacing,
                    request.min_share,
                ) else {
                    return Err(BuildError::Input(format!(
                        "district split {name}: a district of {} walkable hexes cannot be cut \
                         keeping {:.0} % on each side; ask for fewer districts or give polygons",
                        members.len(),
                        100.0 * request.min_share
                    )));
                };
                let below_plane = HalfPlane {
                    normal: [-normal[0], -normal[1]],
                    offset: -offset,
                };
                let (below, above): (Vec<usize>, Vec<usize>) = members
                    .iter()
                    .partition(|&&i| below_plane.contains(samples[i].p));
                cuts.push(CutReport {
                    normal,
                    offset,
                    angle_deg: angle,
                    on_cut,
                    sides: [below.len(), above.len()],
                });
                let mut below_planes = planes.clone();
                below_planes.push(below_plane);
                let mut above_planes = planes;
                above_planes.push(HalfPlane { normal, offset });
                regions[pick] = (below_planes, below);
                regions.push((above_planes, above));
            }
            // Number the districts by centroid, west to east, then north
            // to south.
            let centroid = |members: &[usize]| {
                let n = members.len().max(1) as f64;
                let sum = members.iter().fold([0.0, 0.0], |a, &i| {
                    [a[0] + samples[i].p[0], a[1] + samples[i].p[1]]
                });
                [sum[0] / n, sum[1] / n]
            };
            regions.sort_by(|a, b| {
                let (ca, cb) = (centroid(&a.1), centroid(&b.1));
                ca[0].total_cmp(&cb[0]).then(cb[1].total_cmp(&ca[1]))
            });
            DistrictSplit::new(
                name,
                regions
                    .into_iter()
                    .map(|(planes, _)| Region::HalfPlanes(planes))
                    .collect(),
                request.margin_hexes,
            )?
        }
    };
    // Ownership, the one rule the maps use.
    let mut owned: Vec<Vec<usize>> = vec![Vec::new(); split.len()];
    let mut stranded = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        match split.owner_of(s.p) {
            Some(k) => owned[k].push(i),
            None => stranded.push(s.p),
        }
    }
    if !stranded.is_empty() {
        return Err(BuildError::Input(format!(
            "district split {name} strands {} walkable hexes that no district holds (the first \
             near ({:.0}, {:.0})); cover them with a polygon or end the list with a district \
             without one",
            stranded.len(),
            stranded[0][0],
            stranded[0][1]
        )));
    }
    let total = samples.len();
    let elevations = request.samples.elevations.len();
    let mut districts = Vec::new();
    for (k, members) in owned.iter().enumerate() {
        if members.is_empty() {
            return Err(BuildError::Input(format!(
                "district split {name}: district {k} holds no walkable ground"
            )));
        }
        let points: Vec<[f64; 2]> = members.iter().map(|&i| samples[i].p).collect();
        let extent = span(&samples, members.iter().copied()).size();
        let (window, outside) = fit_window(request.projection, &points, request.centre)?;
        if outside > 0 {
            return Err(BuildError::Input(format!(
                "district split {name}: district {k} spans {:.0} by {:.0} hexes and {outside} of \
                 its {} walkable hexes stay outside the engine's view border (about {FIT_COLUMNS} \
                 by {FIT_ROWS} fit); split into more districts or raise units_per_hex",
                extent[0],
                extent[1],
                members.len()
            )));
        }
        let mut per_elevation = vec![0; elevations];
        for &i in members {
            per_elevation[samples[i].e] += 1;
        }
        districts.push(DistrictPlan {
            index: k,
            window,
            samples: members.len(),
            per_elevation,
            share: members.len() as f64 / total as f64,
            extent_hexes: extent,
            outside,
        });
    }
    Ok(SplitPlan {
        split: Arc::new(split),
        districts,
        cuts,
        overlaps,
    })
}

/// Moves the ends of `stairs` made for the whole source (`whole`, the map
/// index their ends name) to the district map owning each landing:
/// `maps[k]` is district `k`'s map index in the layer. Ends on other maps
/// are kept. A stair with a landing no district holds is left out and
/// named in the second list.
pub fn assign_stairs(
    stairs: &[StairLink],
    split: &DistrictSplit,
    whole: usize,
    maps: &[usize],
) -> (Vec<StairLink>, Vec<String>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    'stairs: for stair in stairs {
        let mut stair = stair.clone();
        for end in &mut stair.ends {
            if end.map != whole {
                continue;
            }
            let point = [f64::from(end.point[0]), f64::from(end.point[1])];
            match split.owner_of(point).and_then(|k| maps.get(k)) {
                Some(&m) => end.map = m,
                None => {
                    dropped.push(format!(
                        "stairs {}: its landing ({:.0}, {:.0}) is in no district of {}",
                        stair.label, end.point[0], end.point[1], split.name
                    ));
                    continue 'stairs;
                }
            }
        }
        kept.push(stair);
    }
    (kept, dropped)
}

/// One crossing of a seam: grids sharing an arrival.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamCrossing {
    pub grid_hexes: Vec<i32>,
    pub arrival_hex: i32,
    pub arrival_orientation: u8,
}

/// The grids of one elevation leading to one other district.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamReport {
    pub elevation: u8,
    pub to_district: usize,
    /// The destination map (`maps/<stem>.map`) and number; the elevation
    /// is the same.
    pub to_file: String,
    pub to_number: u32,
    pub crossings: Vec<SeamCrossing>,
}

impl SeamReport {
    /// Every grid hex of the seam, sorted.
    pub fn hexes(&self) -> Vec<i32> {
        let mut out: Vec<i32> = self
            .crossings
            .iter()
            .flat_map(|c| c.grid_hexes.iter().copied())
            .collect();
        out.sort_unstable();
        out
    }
}

/// A district map's account ([`crate::BuiltMap::district`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DistrictReport {
    pub split: String,
    pub index: usize,
    /// Per elevation: walkable hexes this district owns (before passages),
    /// owned walkable hexes clipped by the view border, walkable ground of
    /// other districts in the window (not walkable here), and walkable
    /// ground no district holds.
    pub owned_walkable: Vec<usize>,
    pub clipped: Vec<usize>,
    pub foreign_walkable: Vec<usize>,
    pub unowned_walkable: Vec<usize>,
    /// Hexes owned (inside the border) and of context around them.
    pub owned_hexes: usize,
    pub context_hexes: usize,
    /// Floor squares given the blank tile beyond the margin (every
    /// elevation).
    pub blanked_squares: usize,
    /// Placements dropped (another district's, or beyond the margin), and
    /// placements kept as unlisted context.
    pub dropped_placements: usize,
    pub context_placements: usize,
    /// Critters another district places.
    pub other_critters: Vec<String>,
    /// Seams by elevation, then destination.
    pub seams: Vec<SeamReport>,
}

impl DistrictReport {
    /// Plain-language lines.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "district {} of {}: walkable owned per elevation {:?}, clipped by the view border \
             {:?}, other districts' {:?}, no district's {:?}; {} hexes owned, {} of context; {} \
             squares blanked; {} placements dropped, {} kept as context; {} critters placed by \
             another district",
            self.index,
            self.split,
            self.owned_walkable,
            self.clipped,
            self.foreign_walkable,
            self.unowned_walkable,
            self.owned_hexes,
            self.context_hexes,
            self.blanked_squares,
            self.dropped_placements,
            self.context_placements,
            self.other_critters.len()
        )];
        for seam in &self.seams {
            lines.push(format!(
                "seam on elevation {} to district {} ({} map {}): {} grid hexes in {} crossings, \
                 arrivals {:?}",
                seam.elevation,
                seam.to_district,
                seam.to_file,
                seam.to_number,
                seam.hexes().len(),
                seam.crossings.len(),
                seam.crossings
                    .iter()
                    .map(|c| c.arrival_hex)
                    .collect::<Vec<_>>()
            ));
        }
        lines
    }
}

/// The seam grid hexes of one elevation split into crossings (module
/// notes): per destination, neighbouring hexes taken breadth first from the
/// lowest, at most [`SEAM_CHUNK`] to a crossing.
pub(crate) fn crossings(grids: &[(i32, usize)]) -> BTreeMap<usize, Vec<Vec<i32>>> {
    let mut by: BTreeMap<usize, BTreeSet<i32>> = BTreeMap::new();
    for (hex, to) in grids {
        by.entry(*to).or_default().insert(*hex);
    }
    let mut out = BTreeMap::new();
    for (to, mut left) in by {
        let mut chunks = Vec::new();
        while let Some(&start) = left.iter().next() {
            let mut chunk = Vec::new();
            let mut queue = VecDeque::from([start]);
            let mut seen = BTreeSet::from([start]);
            while let Some(h) = queue.pop_front() {
                if chunk.len() == SEAM_CHUNK {
                    break;
                }
                chunk.push(h);
                for n in neighbours(h) {
                    if left.contains(&n) && seen.insert(n) {
                        queue.push_back(n);
                    }
                }
            }
            for h in &chunk {
                left.remove(h);
            }
            chunk.sort_unstable();
            chunks.push(chunk);
        }
        out.insert(to, chunks);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygons_and_half_planes_own_points() {
        let split = DistrictSplit::new(
            "t",
            vec![
                Region::Polygon(vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]),
                Region::Rest,
            ],
            8,
        )
        .unwrap();
        assert_eq!(split.owner_of([5.0, 5.0]), Some(0));
        assert_eq!(split.owner_of([15.0, 5.0]), Some(1));
        let h = HalfPlane {
            normal: [1.0, 0.0],
            offset: 2.0,
        };
        assert!(h.contains([2.0, 0.0]) && !h.contains([1.9, 0.0]));
        assert!(DistrictSplit::new("t", vec![Region::Rest, Region::Rest], 8).is_err());
        assert!(DistrictSplit::new("t", vec![Region::Rest], 8).is_err());
    }

    #[test]
    fn polygons_turn_with_the_yaw() {
        let yaw = WorldYaw::new([0.0, 0.0], 90.0);
        // A square east of the centre: after a quarter turn clockwise it
        // lies south.
        let split = DistrictSplit::from_polygons(
            "t",
            &[
                Some(vec![[10.0, -5.0], [20.0, -5.0], [20.0, 5.0], [10.0, 5.0]]),
                None,
            ],
            &yaw,
            8,
        )
        .unwrap();
        let east = [15.0, 0.0];
        assert_eq!(split.owner_of(yaw.apply_xy64(east[0], east[1])), Some(0));
        assert_eq!(
            split.owner_of(east),
            Some(1),
            "the unturned point is elsewhere"
        );
        assert!(yaw.apply_xy64(east[0], east[1])[1] < -10.0);
    }

    #[test]
    fn crossings_are_short_contiguous_runs() {
        // A row of seven neighbouring hexes towards district 1.
        let row: Vec<(i32, usize)> = (0..7).map(|c| (100 * 200 + 50 + c, 1)).collect();
        let out = crossings(&row);
        let chunks = &out[&1];
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| c.len() <= SEAM_CHUNK));
        let all: BTreeSet<i32> = chunks.iter().flatten().copied().collect();
        assert_eq!(all.len(), 7);
    }

    #[test]
    fn auto_parses() {
        assert_eq!(SplitSpec::parse_auto("auto:3").unwrap(), SplitSpec::Auto(3));
        assert!(SplitSpec::parse_auto("auto:1").is_err());
        assert!(SplitSpec::parse_auto("three").is_err());
    }
}
