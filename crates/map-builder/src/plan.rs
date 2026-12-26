//! Planning (`DESIGN-levels.md` (b)): what is decided per map and per
//! elevation before any file is written. Phase A ([`plan_map`]) reads the
//! inputs: walkability and door grids. Phase B (`links`) resolves exits,
//! door links and stairs between the plans. Phase C ([`reconnect`],
//! [`place_critters`]) joins islands, chooses the entrance and places the
//! critters, per elevation.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use vault_formats::HexGrid;

use crate::cover::{Cover, Sight};
use crate::critters::{self, Spot};
use crate::exits::{DoorExit, DoorGrid, DoorKind};
use crate::layer::{TILE_HEIGHT, TILE_WIDTH};
use crate::walk::{self, Frame, HEXES, Verdict, WalkStats};
use crate::{
    BLANK_SQUARE, BuildError, BuildOptions, CRITTER_BASE_FROM, ElevationInput, EntranceReport,
    InteractiveReport, InteriorBuild, InteriorDoor, IslandReport, LOOT_BASE_FROM, LayerInput,
    LinkKind, MapInput, PassageReport, Placement, Role, SkippedCritter, SkippedTeleport,
    base_file_paths, islands, passages,
};

/// Items never block (the engine ignores item art for movement anyway).
pub(crate) fn effective_blocking(role: Role, blocking: bool) -> bool {
    blocking && !matches!(role, Role::Item | Role::FloorPiece)
}

/// Whether the engine stops a walker at this object: blocking, and wall
/// or scenery art (item and misc art never block movement).
pub(crate) fn engine_blocks(role: Role, blocking: bool) -> bool {
    blocking && matches!(role, Role::WallStrip | Role::Scenery | Role::Door)
}

pub(crate) fn role_art(role: Role) -> crate::ArtCategory {
    match role {
        Role::WallStrip => crate::ArtCategory::Walls,
        Role::Scenery | Role::Door | Role::FloorPiece => crate::ArtCategory::Scenery,
        Role::Container | Role::Item => crate::ArtCategory::Items,
    }
}

/// How doors are treated in this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoorMode {
    /// No door is converted ([`crate::LayerOptions::isolated`]).
    Isolated,
    /// Exterior maps make stub maps; interior maps list their doors.
    Stubs,
    /// Doors into maps of the layer are linked; the rest as `Stubs`.
    Linked,
}

/// A link planned from one elevation to a map of the layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedLink {
    pub kind: LinkKind,
    pub from: String,
    pub door_hex: Option<i32>,
    pub grid: Vec<i32>,
    pub steps: i32,
    /// Map index, elevation, arrival hex, facing.
    pub to: (usize, u8, i32, u8),
    /// The arrival is the target map's entrance hex once it is chosen
    /// (a door into a hub interior whose partner opens the town map;
    /// `links::retarget_to_entrances`).
    pub to_entrance: bool,
}

/// Exit grids that open the town map ([`crate::hub`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedTown {
    pub kind: crate::hub::TownExitKind,
    pub from: String,
    pub door_hex: Option<i32>,
    pub grid: Vec<i32>,
    /// The world-map exit of a whole-world exterior (`links::world_exit`),
    /// placed beside the entrance rather than by a door: it says nothing
    /// about which ground reaches the map's doors.
    pub world: bool,
}

/// One elevation's plan.
pub(crate) struct ElevationPlan<'a> {
    pub input: &'a ElevationInput<'a>,
    /// The map's options with this elevation's band.
    pub options: BuildOptions,
    pub placements: Cow<'a, [Placement]>,
    /// Placements written hidden ([`BuildOptions::hidden`]): they take no
    /// part in anything above, only in prototypes, link clearance and the
    /// written objects.
    pub hidden_placements: Vec<Placement>,
    pub engine_blocked: Vec<bool>,
    pub open: Vec<bool>,
    pub placement_blocks: Vec<bool>,
    pub verdicts: Vec<Verdict>,
    pub stats: WalkStats,
    pub walkable: Vec<bool>,
    pub door_hexes: BTreeSet<i32>,
    /// Hub maps: the hexes of the inner doors (doors that do not teleport,
    /// `exits::inner_doors`), which link arrivals never rely on opening;
    /// empty elsewhere.
    pub inner_doors: BTreeSet<i32>,
    pub cover: Cover<'a>,
    /// Door grids found in phase A (stub and link doors).
    pub doors: Vec<DoorGrid>,
    /// Stairs grids found in phase B, by stair index.
    pub stair_grids: Vec<(usize, Vec<i32>, i32)>,
    pub door_exits: Vec<DoorExit>,
    pub links: Vec<PlannedLink>,
    /// Exit grids that open the town map (hub maps, phase B).
    pub town_exits: Vec<PlannedTown>,
    /// Arrival hexes other links lead to here.
    pub arrivals: Vec<(i32, String)>,
    pub skipped: Vec<SkippedTeleport>,
    pub passages: Vec<PassageReport>,
    pub islands_left: Vec<IslandReport>,
    /// Components closed as unreached ([`crate::LayerOptions::close_unreached`]):
    /// first hex, size, what they held.
    pub closed: Vec<(i32, usize, Vec<String>)>,
    /// Unreached components kept because a critter would stand on them
    /// ([`crate::reach::Perch`]).
    pub perches: Vec<crate::reach::Perch>,
    /// With closing on: the critters (indices into the map's critters)
    /// that would have been placed on this elevation before anything was
    /// closed; `None` when closing is off.
    pub placed_before_closing: Option<Vec<usize>>,
    /// Items and containers moved off link hexes ([`crate::clearance`]).
    pub moved_off_links: usize,
    pub opened: BTreeSet<i32>,
    /// Hexes a door's exit grid gave back because they are the only way
    /// ([`crate::ways`]): no person stands on them.
    pub ways: BTreeSet<i32>,
    /// What closes a way here, and where ([`crate::closers`]).
    pub closed_ways: Vec<crate::closers::ClosedWay>,
    pub border: Vec<i32>,
    pub entrance: Option<EntranceReport>,
    pub spots: Vec<Spot>,
    /// Where the hidden critters of this elevation stand
    /// ([`crate::CritterPlacement::hidden`]), after the visible ones.
    pub hidden_spots: Vec<Spot>,
    pub skipped_critters: Vec<SkippedCritter>,
    pub places_off_cuts: crate::PlaceCutCounts,
    /// The furniture footprints that apply here, and the hexes they alone
    /// blocked.
    pub footprints: crate::furniture::ElevationFootprints,
    pub footprint_blocked: usize,
    /// Target B: the hexes that get a wall blocker (sorted), and the wall
    /// hexes left without one because a door stands there.
    pub wall_hexes: Vec<i32>,
    pub walls_on_doors: usize,
    /// Target B: wall hexes left without a blocker because an interactive
    /// object stands there, wall hexes opened for an approach, and the
    /// interactive references still without one.
    pub walls_on_objects: usize,
    pub opened_for_approach: usize,
    pub unreachable: Vec<(String, i32)>,
    /// Target B: items moved next to a walkable hex for the reach across
    /// one hex (crate notes, "Target B"): `(reference, from, to)`.
    pub moved_for_reach: Vec<(String, i32, i32)>,
    /// Target B: interactive references without an approach here that are
    /// reached on another elevation of the map (a copy of the reference on
    /// a storey it does not stand on): `(reference, hex)`.
    pub reached_elsewhere: Vec<(String, i32)>,
    /// District maps: the seam grid hexes found in phase A with the
    /// district each leads to (sorted by hex), the hexes this district owns,
    /// the floor squares blanked beyond the margin, the references whose
    /// placements here are context only (never listed), and the counts of
    /// [`crate::districts::DistrictReport`].
    pub seam_grids: Vec<(i32, usize)>,
    pub owned: Option<Vec<bool>>,
    pub blank_squares: Option<Vec<bool>>,
    pub context_refs: BTreeSet<String>,
    pub district_counts: DistrictCounts,
}

/// What masking one elevation by its district found.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DistrictCounts {
    pub owned_walkable: usize,
    pub clipped: usize,
    pub foreign: usize,
    pub unowned: usize,
    pub dropped: usize,
    pub context: usize,
}

impl ElevationPlan<'_> {
    /// Whether `other` is the door that `door` of this elevation leads to.
    pub(crate) fn is_partner(&self, door: &str, other: &str) -> bool {
        self.doors
            .iter()
            .any(|d| d.door == door && d.teleport.door.to_string() == other)
    }

    /// Whether the thing of this reference is written hidden.
    pub(crate) fn starts_hidden(&self, reference: &str) -> bool {
        self.hidden_placements
            .iter()
            .any(|p| p.reference == reference)
    }

    /// Every exit grid hex of the elevation: stub exits and links.
    pub(crate) fn grid_hexes(&self) -> BTreeSet<i32> {
        self.door_exits
            .iter()
            .flat_map(|e| e.grid_hexes.iter().copied())
            .chain(self.links.iter().flat_map(|l| l.grid.iter().copied()))
            .chain(self.town_exits.iter().flat_map(|t| t.grid.iter().copied()))
            .collect()
    }

    /// Return hexes of the stub exits and arrival hexes of links.
    pub(crate) fn arrival_hexes(&self) -> BTreeSet<i32> {
        self.door_exits
            .iter()
            .map(|e| e.return_hex)
            .chain(self.arrivals.iter().map(|(hex, _)| *hex))
            .collect()
    }

    /// Every candidate grid hex found so far (door grids of any kind and
    /// stairs grids): what no arrival may land on.
    pub(crate) fn candidate_grids(&self) -> BTreeSet<i32> {
        self.doors
            .iter()
            .flat_map(|d| d.grid.iter().copied())
            .chain(self.stair_grids.iter().flat_map(|s| s.1.iter().copied()))
            .chain(self.seam_grids.iter().map(|(hex, _)| *hex))
            .chain(self.town_exits.iter().flat_map(|t| t.grid.iter().copied()))
            .collect()
    }
}

/// Where a critter stands relative to the floor levels.
pub(crate) enum CritterLevel {
    Floor,
    /// Its reference is not in the cells.
    Unknown,
    Other(f32),
}

/// One map's plan.
pub(crate) struct MapPlan<'a> {
    pub input: &'a MapInput<'a>,
    pub stem: String,
    pub number: u32,
    pub frame: Frame,
    pub elevations: Vec<ElevationPlan<'a>>,
    pub entrance_elevation: usize,
    pub interactive: InteractiveReport,
    pub notes: Vec<String>,
    /// Doors listed, not converted (isolated builds, interior maps without
    /// links).
    pub listed_doors: Vec<InteriorDoor>,
    /// Per critter: the elevation whose pass places or skips it, its
    /// search radius or the reason it is skipped, and its level.
    pub critter_elevation: Vec<usize>,
    pub critter_radius: Vec<Result<i32, String>>,
    pub levels: Vec<CritterLevel>,
    pub window_centre: [f64; 2],
    /// An interior entrance elevation's target and whether it was given.
    pub entrance_near: Option<([f64; 2], bool)>,
    /// An exterior entrance elevation's target
    /// ([`BuildOptions::entrance_near`]), when given and finite.
    pub exterior_entrance: Option<[f64; 2]>,
    /// The level surfaces of an exterior map of levels.
    pub level_geometry: Option<crate::levels::LevelGeometry>,
    /// The same surfaces matched the way they were before height bounds
    /// ([`LegacyLevelGeometry`]): only to report what the bounds change.
    pub legacy_level_geometry: Option<LegacyLevelGeometry>,
    /// A district map: its build, and its map-wide counts.
    pub district: Option<DistrictState>,
    /// Per critter: another district places it.
    pub critter_foreign: Vec<bool>,
    /// What the build made of the map's route plan ([`crate::routes`]).
    pub routes: Option<crate::routes::RouteBuildReport>,
    /// A hub pocket: placements and critters of other levels left off.
    pub hub_dropped: Vec<String>,
    /// The ground its window cuts off ([`crate::cut_off`]).
    pub cut_off: Vec<crate::cut_off::CutOffReport>,
}

/// A district map's own facts ([`crate::districts`]).
pub(crate) struct DistrictState {
    pub build: crate::districts::DistrictBuild,
    pub owned_hexes: usize,
    pub context_hexes: usize,
    pub blanked_squares: usize,
    pub other_critters: Vec<String>,
}

impl DistrictState {
    /// Whether this district owns source point `p`.
    pub(crate) fn owns(&self, p: [f64; 2]) -> bool {
        self.build.split.owner_of(p) == Some(self.build.index)
    }
}

impl MapPlan<'_> {
    pub(crate) fn entrance_hex(&self) -> Option<i32> {
        self.elevations[self.entrance_elevation]
            .entrance
            .map(|e| e.hex)
    }

    /// A whole-world layer's exterior placed by its entrance point: the
    /// maps `links::world_exit` gives a world-map exit (not a hub map), with
    /// an exterior entrance target.
    pub(crate) fn whole_world_exterior(&self) -> bool {
        self.input.options.world_exit
            && self.input.options.hub.is_none()
            && self.exterior_entrance.is_some()
    }
}

/// The surface match of an exterior map of levels as it was before height
/// bounds (the rule of [`crate::levels::LevelSplit::legacy_level_of_point`],
/// per elevation): the height difference to a triangle under the point at
/// any height, else plan distance plus height difference to one within
/// [`crate::levels::NEAR_RADIUS`], after every surface under it. Kept only to
/// report the critters and teleport arrivals whose elevation
/// [`crate::levels::LevelGeometry`]'s bounded match changes.
pub(crate) struct LegacyLevelGeometry {
    /// Per elevation with a level: its triangles' corners.
    per: Vec<(usize, Vec<[[f32; 3]; 3]>)>,
    tolerance: f64,
}

impl LegacyLevelGeometry {
    /// `None` when no elevation has a level.
    pub(crate) fn new(
        cells: &[mir::CellDoc],
        levels: &[Option<&crate::ExteriorLevel>],
    ) -> Option<Self> {
        if levels.iter().all(Option::is_none) {
            return None;
        }
        let tris = crate::storeys::read_triangles(cells, false);
        let per = levels
            .iter()
            .enumerate()
            .filter_map(|(e, level)| {
                let level = (*level)?;
                Some((
                    e,
                    tris.iter()
                        .filter(|t| level.triangles.contains(&(t.navmesh.clone(), t.index)))
                        .map(|t| t.corners)
                        .collect(),
                ))
            })
            .collect();
        Some(Self {
            per,
            tolerance: f64::from(crate::levels::LevelOptions::default().tolerance),
        })
    }

    fn score(&self, tris: &[[[f32; 3]; 3]], p: [f32; 3]) -> Option<f64> {
        let q = [f64::from(p[0]), f64::from(p[1])];
        let plan = |c: &[[f32; 3]; 3]| c.map(|v| [f64::from(v[0]), f64::from(v[1])]);
        // The plane's height at the point, clamped to the corners' range
        // (the mean height for a vertical triangle).
        let clamped_z = |c: &[[f32; 3]; 3]| {
            let [a, b, k] = *c;
            let lo = c.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min);
            let hi = c.iter().map(|v| v[2]).fold(f32::NEG_INFINITY, f32::max);
            let det = (b[1] - k[1]) * (a[0] - k[0]) + (k[0] - b[0]) * (a[1] - k[1]);
            let z = if det.abs() <= f32::EPSILON {
                (a[2] + b[2] + k[2]) / 3.0
            } else {
                let l1 = ((b[1] - k[1]) * (p[0] - k[0]) + (k[0] - b[0]) * (p[1] - k[1])) / det;
                let l2 = ((k[1] - a[1]) * (p[0] - k[0]) + (a[0] - k[0]) * (p[1] - k[1])) / det;
                l1 * a[2] + l2 * b[2] + (1.0 - l1 - l2) * k[2]
            };
            z.clamp(lo, hi)
        };
        let under = tris
            .iter()
            .filter(|c| walk::covers(q, plan(c), self.tolerance))
            .map(|c| f64::from((clamped_z(c) - p[2]).abs()))
            .min_by(f64::total_cmp);
        if under.is_some() {
            return under;
        }
        let segment = |a: [f64; 2], b: [f64; 2]| {
            let d = [b[0] - a[0], b[1] - a[1]];
            let length = d[0] * d[0] + d[1] * d[1];
            let u = if length > 0.0 {
                (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (a[0] + u * d[0] - q[0]).hypot(a[1] + u * d[1] - q[1])
        };
        tris.iter()
            .filter_map(|c| {
                let [a, b, k] = plan(c);
                let d = [(a, b), (b, k), (k, a)]
                    .into_iter()
                    .map(|(u, v)| segment(u, v))
                    .fold(f64::INFINITY, f64::min);
                (d <= f64::from(crate::levels::NEAR_RADIUS)).then(|| {
                    let z = c.iter().map(|v| v[2]).sum::<f32>() / 3.0;
                    1e6 + d + f64::from((z - p[2]).abs())
                })
            })
            .min_by(f64::total_cmp)
    }

    /// The elevation the match before height bounds put `p` on; `None`
    /// when no level surface is under or near it.
    pub(crate) fn elevation_of(&self, p: [f32; 3]) -> Option<usize> {
        if !p.iter().all(|v| v.is_finite()) {
            return None;
        }
        self.per
            .iter()
            .filter_map(|(e, tris)| self.score(tris, p).map(|s| (s, *e)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, e)| e)
    }
}

/// Prefix an input error with the map (and elevation) when the layer has
/// more than one of either, so that single-map messages are unchanged.
pub(crate) fn locate(error: BuildError, map: &str, elevation: Option<usize>) -> BuildError {
    match error {
        BuildError::Input(message) => BuildError::Input(match elevation {
            Some(e) => format!("map {map}, elevation {e}: {message}"),
            None => format!("map {map}: {message}"),
        }),
        other => other,
    }
}

/// The base files check of the crate notes.
pub(crate) fn validate_base(layer: &LayerInput) -> Result<(), BuildError> {
    if layer.base_files.is_empty() {
        return Ok(());
    }
    let paths = base_file_paths();
    let mut needed: Vec<&str> = paths[..CRITTER_BASE_FROM].to_vec();
    let figures = layer.options.catalogue.as_ref().is_some_and(|c| {
        c.items
            .values()
            .any(|item| item.figure.iter().any(Option::is_some))
    });
    if layer.maps.iter().any(|m| !m.critters.is_empty()) || figures {
        needed.extend(
            paths[CRITTER_BASE_FROM..LOOT_BASE_FROM]
                .iter()
                .filter(|path| {
                    **path != critters::AI_TXT || layer.options.critter_ai_packet.is_none()
                }),
        );
    }
    if layer.options.catalogue.is_some() {
        needed.extend(&paths[LOOT_BASE_FROM..]);
    }
    let missing: Vec<&str> = needed
        .into_iter()
        .filter(|path| !layer.base_files.contains_key(*path))
        .collect();
    if !missing.is_empty() {
        return Err(BuildError::Input(format!(
            "base files are supplied but {} missing: {}; a layer list built without its base \
             file would replace the install's list with a shorter one",
            if missing.len() == 1 {
                "this one is"
            } else {
                "these are"
            },
            missing.join(", ")
        )));
    }
    Ok(())
}

/// One elevation's inputs.
pub(crate) fn validate_elevation(input: &ElevationInput) -> Result<(), BuildError> {
    let ground = &input.ground;
    if ground.squares.len() != 10_000 {
        return Err(BuildError::Input(format!(
            "the ground has {} squares; a map has 10000",
            ground.squares.len()
        )));
    }
    for (index, tile) in ground.tiles.iter().enumerate() {
        if tile.len() != TILE_WIDTH * TILE_HEIGHT {
            return Err(BuildError::Input(format!(
                "library tile {index} has {} bytes; a tile is 80 × 36",
                tile.len()
            )));
        }
    }
    if let Some((square, tile)) = ground
        .squares
        .iter()
        .enumerate()
        .find(|(_, tile)| **tile != BLANK_SQUARE && usize::from(**tile) >= ground.tiles.len())
    {
        return Err(BuildError::Input(format!(
            "square {square} names library tile {tile}; the library has {}",
            ground.tiles.len()
        )));
    }
    for (index, image) in input.art.iter().enumerate() {
        let area = (image.width as usize).checked_mul(image.height as usize);
        if area != Some(image.pixels.len()) {
            return Err(BuildError::Input(format!(
                "art {index} ({}) has {} pixel bytes for {}×{}",
                image.source,
                image.pixels.len(),
                image.width,
                image.height
            )));
        }
    }
    for (index, placement) in input.placements.iter().enumerate() {
        let Some(image) = input.art.get(placement.art) else {
            return Err(BuildError::Input(format!(
                "placement {index} names art {}; there are {}",
                placement.art,
                input.art.len()
            )));
        };
        if !(0..HEXES as i32).contains(&placement.hex) {
            return Err(BuildError::Input(format!(
                "placement {index} is on hex {}, outside 0 to 39999",
                placement.hex
            )));
        }
        if image.category != role_art(placement.role) {
            return Err(BuildError::Input(format!(
                "placement {index} is a {:?} with {:?} art; it needs {:?} art",
                placement.role,
                image.category,
                role_art(placement.role)
            )));
        }
    }
    if let Some(hex) = input
        .blocked_hexes
        .iter()
        .find(|hex| !(0..HEXES as i32).contains(*hex))
    {
        return Err(BuildError::Input(format!(
            "blocked hex {hex} is outside 0 to 39999"
        )));
    }
    if let Some(hex) = input.backdrop.as_ref().and_then(|b| {
        b.wall_hexes
            .iter()
            .find(|hex| !(0..HEXES as i32).contains(*hex))
    }) {
        return Err(BuildError::Input(format!(
            "backdrop wall hex {hex} is outside 0 to 39999"
        )));
    }
    if let Some(under) = input.backdrop.as_ref().and_then(|b| b.under_floor.as_ref()) {
        if under.squares.len() != 10_000 {
            return Err(BuildError::Input(format!(
                "the under-floor has {} squares; a map has 10000",
                under.squares.len()
            )));
        }
        if let Some((index, tile)) = under
            .tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| tile.len() != TILE_WIDTH * TILE_HEIGHT)
        {
            return Err(BuildError::Input(format!(
                "under-floor tile {index} has {} bytes; a tile is 80 × 36",
                tile.len()
            )));
        }
        if let Some((square, value)) = under
            .squares
            .iter()
            .enumerate()
            .find(|(_, v)| under.tile_of(**v).is_some_and(|t| t >= under.tiles.len()))
        {
            return Err(BuildError::Input(format!(
                "under-floor square {square} names tile entry {value}; entries 0 and 1 are \
                 blank and the {} tiles are entries 2 to {}",
                under.tiles.len(),
                under.tiles.len() + 1
            )));
        }
    }
    Ok(())
}

fn validate_interior(interior: &InteriorBuild) -> Result<(), BuildError> {
    let finite_point = |p: [f32; 2]| p.iter().all(|v| v.is_finite());
    if !interior.floor_z.is_finite()
        || !(interior.below.is_finite() && interior.below >= 0.0)
        || !(interior.above.is_finite() && interior.above >= 0.0)
    {
        return Err(BuildError::Input(format!(
            "interior floor z {} with band -{} / +{}: the floor must be finite and the band \
             finite and not negative",
            interior.floor_z, interior.below, interior.above
        )));
    }
    if interior.entrance_near.is_some_and(|p| !finite_point(p)) {
        return Err(BuildError::Input(format!(
            "interior entrance point {:?} is not finite",
            interior.entrance_near
        )));
    }
    if interior.clamp_radius < 0 {
        return Err(BuildError::Input(format!(
            "interior clamp radius {} is negative",
            interior.clamp_radius
        )));
    }
    Ok(())
}

/// One map's inputs, in the order the single-map build checked them.
pub(crate) fn validate_map(
    map: &MapInput,
    layer: &LayerInput,
    multi: bool,
) -> Result<(), BuildError> {
    let count = map.elevations.len();
    if !(1..=3).contains(&count) {
        return Err(locate(
            BuildError::Input(format!("{count} elevations; a map has 1 to 3")),
            map.map_name,
            None,
        ));
    }
    if map
        .entrance_elevation
        .is_some_and(|e| usize::from(e) >= count)
    {
        return Err(locate(
            BuildError::Input(format!(
                "entrance elevation {:?} is not one of its {count}",
                map.entrance_elevation
            )),
            map.map_name,
            None,
        ));
    }
    if map.options.interior.is_some() {
        return Err(locate(
            BuildError::Input(
                "BuildOptions::interior is set; in a layer each ElevationInput carries its band"
                    .into(),
            ),
            map.map_name,
            None,
        ));
    }
    if map.options.level.is_some() {
        return Err(locate(
            BuildError::Input(
                "BuildOptions::level is set; in a layer each ElevationInput carries its level"
                    .into(),
            ),
            map.map_name,
            None,
        ));
    }
    if map.options.backdrop.is_some() {
        return Err(locate(
            BuildError::Input(
                "BuildOptions::backdrop is set; in a layer each ElevationInput carries its \
                 backdrop"
                    .into(),
            ),
            map.map_name,
            None,
        ));
    }
    if let Some(district) = &map.options.district
        && district.index >= district.split.len()
    {
        return Err(locate(
            BuildError::Input(format!(
                "district {} of split {}, which has {}",
                district.index,
                district.split.name,
                district.split.len()
            )),
            map.map_name,
            None,
        ));
    }
    if let Some(e) = map
        .elevations
        .iter()
        .position(|e| e.interior.is_some() && e.level.is_some())
    {
        return Err(locate(
            BuildError::Input(format!(
                "elevation {e} has both an interior band and an exterior level"
            )),
            map.map_name,
            None,
        ));
    }
    let o = &map.options;
    let l = &layer.options;
    if o.standalone != l.standalone
        || o.write_maps_txt != l.write_maps_txt
        || o.critter_ai_packet != l.critter_ai_packet
        || o.critter_team != l.critter_team
    {
        return Err(locate(
            BuildError::Input(
                "its BuildOptions disagree with LayerOptions on standalone, write_maps_txt, \
                 critter_ai_packet or critter_team"
                    .into(),
            ),
            map.map_name,
            None,
        ));
    }
    if o.catalogue.is_some() && o.catalogue != l.catalogue {
        return Err(locate(
            BuildError::Input(
                "its BuildOptions::catalogue differs from LayerOptions::catalogue; give the \
                 layer's catalogue, or none"
                    .into(),
            ),
            map.map_name,
            None,
        ));
    }
    for (e, elevation) in map.elevations.iter().enumerate() {
        validate_elevation(elevation).map_err(|error| {
            if multi {
                locate(error, map.map_name, Some(e))
            } else {
                error
            }
        })?;
    }
    let wrap = |error: BuildError| {
        if multi {
            locate(error, map.map_name, None)
        } else {
            error
        }
    };
    for (index, critter) in map.critters.iter().enumerate() {
        if critter.art >= layer.critter_art.len() {
            return Err(wrap(BuildError::Input(format!(
                "critter {index} ({}) names critter art {}; there are {}",
                critter.reference,
                critter.art,
                layer.critter_art.len()
            ))));
        }
    }
    if !map.critters.is_empty() {
        if l.critter_team <= 0 {
            return Err(wrap(BuildError::Input(format!(
                "critter team {} is not allowed: team 0 is the player's and teams are not \
                 negative",
                l.critter_team
            ))));
        }
        if l.critter_ai_packet.is_some_and(|packet| packet < 0) {
            return Err(wrap(BuildError::Input(format!(
                "critter AI packet {:?} is negative",
                l.critter_ai_packet
            ))));
        }
    }
    for (e, elevation) in map.elevations.iter().enumerate() {
        if let Some(interior) = &elevation.interior {
            validate_interior(interior).map_err(|error| {
                if multi {
                    locate(error, map.map_name, Some(e))
                } else {
                    error
                }
            })?;
        }
    }
    Ok(())
}

/// Which maps each cell builds: `cell form -> maps`, an interior map
/// owning its interior cells and an exterior map its exterior cells.
#[derive(Debug, Default)]
pub(crate) struct CellIndex {
    pub cells: BTreeMap<String, Vec<usize>>,
}

impl CellIndex {
    pub(crate) fn new(maps: &[MapInput]) -> Self {
        let mut cells: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, map) in maps.iter().enumerate() {
            let interior = map.elevations.iter().any(|e| e.interior.is_some());
            for cell in map.cells.iter().filter(|c| c.is_interior() == interior) {
                let owners = cells.entry(cell.form.to_string()).or_default();
                if !owners.contains(&index) {
                    owners.push(index);
                }
            }
        }
        Self { cells }
    }
}

/// Every teleport door of `cells` whose cell is interior (`interior`) or
/// exterior, sorted by form key, with the hex of its door placement on the
/// first elevation that places it.
fn listed_doors(
    cells: &[mir::CellDoc],
    interior: bool,
    placements: &[&[Placement]],
) -> Vec<InteriorDoor> {
    let mut doors: BTreeMap<String, InteriorDoor> = BTreeMap::new();
    for cell in cells.iter().filter(|cell| cell.is_interior() == interior) {
        for reference in &cell.references {
            let Some(teleport) = &reference.teleport else {
                continue;
            };
            let form = reference.form.to_string();
            doors.entry(form.clone()).or_insert_with(|| InteriorDoor {
                hex: placements.iter().find_map(|list| {
                    list.iter()
                        .find(|p| p.role == Role::Door && p.reference == form)
                        .map(|p| p.hex)
                }),
                door: form,
                destination: teleport.cell.as_ref().map(|c| c.form.to_string()),
                destination_editor_id: teleport.cell.as_ref().and_then(|c| c.editor_id.clone()),
            });
        }
    }
    doors.into_values().collect()
}

/// Phase A for one map: walkability and door grids per elevation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_map<'a>(
    input: &'a MapInput<'a>,
    stem: String,
    number: u32,
    mode: DoorMode,
    index: &CellIndex,
    references: &BTreeMap<String, mir::Reference>,
    single: bool,
) -> Result<MapPlan<'a>, BuildError> {
    let frame = Frame::new(&input.window, input.projection)?;
    let interior_map = input.elevations.iter().any(|e| e.interior.is_some());
    let multi_elevation = input.elevations.len() > 1;
    let mut notes = Vec::new();
    let mut elevations = Vec::new();
    let interactive_keys = &input.options.interactive;
    let mut interactive = InteractiveReport {
        references: interactive_keys.len(),
        ..InteractiveReport::default()
    };
    let mut matched: BTreeSet<&str> = BTreeSet::new();
    let entrance_elevation = usize::from(input.entrance_elevation.unwrap_or_else(|| {
        input
            .elevations
            .iter()
            .position(|e| {
                e.interior
                    .as_ref()
                    .is_some_and(|i| i.entrance_near.is_some())
            })
            .unwrap_or(0) as u8
    }));
    // A district map (crate::districts): what it owns, its context, and
    // where its references stand.
    let district = input.options.district.as_ref();
    let masks = district.map(|d| crate::districts::district_masks(&frame, &d.split, d.index));
    let ref_positions: BTreeMap<String, [f64; 2]> = if district.is_some() {
        input
            .cells
            .iter()
            .flat_map(|cell| cell.references.iter())
            .map(|r| {
                (
                    r.form.to_string(),
                    [
                        f64::from(r.transform.position[0]),
                        f64::from(r.transform.position[1]),
                    ],
                )
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    let blank_squares = masks.as_ref().map(|m| {
        let mut keep = vec![false; 10_000];
        for hex in (0..HEXES as i32).filter(|h| m.context[*h as usize]) {
            if let Some(square) = Frame::square_of_hex(hex) {
                keep[square as usize] = true;
            }
        }
        keep.into_iter().map(|k| !k).collect::<Vec<bool>>()
    });
    // Target B: references with a reachable approach on an elevation
    // already planned.
    let mut reached_refs: BTreeSet<String> = BTreeSet::new();
    // A hub pocket (crate::hub): what other levels own is left off.
    let hub = input.options.hub.as_ref();
    let pocket = hub.and_then(|h| h.pocket.as_ref());
    let mut hub_dropped: Vec<String> = Vec::new();
    for (e, elevation) in input.elevations.iter().enumerate() {
        let mut options = input.options.clone();
        options.interior = elevation.interior.clone();
        options.level = elevation.level.clone();
        if hub.is_some() {
            options.entrance_in_main = true;
        }
        let (placements, report) =
            crate::readability::protect(elevation.placements, interactive_keys);
        // A district keeps its own references, and other districts'
        // scenery within its margin as context only.
        let mut counts = DistrictCounts::default();
        let mut context_refs = BTreeSet::new();
        let placements = match (district, &masks) {
            (Some(d), Some(m)) => {
                let mut kept = Vec::with_capacity(placements.len());
                for p in placements.iter() {
                    let owner = match ref_positions.get(&p.reference) {
                        Some(q) => d.split.owner_of(*q),
                        None => m.owner[p.hex as usize],
                    };
                    if owner == Some(d.index) {
                        kept.push(p.clone());
                        continue;
                    }
                    let exclusive = matches!(p.role, Role::Door | Role::Container | Role::Item)
                        || interactive_keys.contains(&p.reference)
                        || input.options.hidden.contains(&p.reference)
                        || d.exclusive.contains(&p.reference);
                    if !exclusive && m.context[p.hex as usize] {
                        counts.context += 1;
                        context_refs.insert(p.reference.clone());
                        kept.push(p.clone());
                    } else {
                        counts.dropped += 1;
                    }
                }
                Cow::Owned(kept)
            }
            _ => placements,
        };
        let placements = match pocket {
            Some(pocket) => {
                let mut kept = Vec::with_capacity(placements.len());
                for p in placements.iter() {
                    match pocket.owner.get(&p.reference) {
                        Some(level) if *level != pocket.level => {
                            let exclusive =
                                matches!(p.role, Role::Door | Role::Container | Role::Item)
                                    || interactive_keys.contains(&p.reference)
                                    || input.options.hidden.contains(&p.reference)
                                    || pocket.exclusive.contains(&p.reference);
                            if exclusive {
                                hub_dropped.push(format!("{} (level {level})", p.reference));
                            } else {
                                kept.push(p.clone());
                            }
                        }
                        _ => kept.push(p.clone()),
                    }
                }
                Cow::Owned(kept)
            }
            None => placements,
        };
        // Hidden placements (children of an enable group that start
        // disabled) stand apart from everything the plan reads.
        let (placements, hidden_placements) = if input.options.hidden.is_empty() {
            (placements, Vec::new())
        } else {
            let (hidden, shown): (Vec<Placement>, Vec<Placement>) = placements
                .iter()
                .cloned()
                .partition(|p| input.options.hidden.contains(&p.reference));
            (Cow::Owned(shown), hidden)
        };
        interactive.placements += report.placements;
        interactive.kept_upright += report.kept_upright;
        for p in elevation.placements {
            if let Some(key) = interactive_keys.get(&p.reference) {
                matched.insert(key);
            }
        }
        let mut blocked = vec![false; HEXES];
        let mut engine_blocked = vec![false; HEXES];
        let mut open = vec![false; HEXES];
        for hex in elevation.blocked_hexes {
            blocked[*hex as usize] = true;
        }
        let mut placement_blocks = vec![false; HEXES];
        for placement in placements.iter() {
            let hex = placement.hex as usize;
            if effective_blocking(placement.role, placement.blocking) {
                placement_blocks[hex] = true;
                blocked[hex] = true;
            }
            if engine_blocks(placement.role, placement.blocking) {
                engine_blocked[hex] = true;
            }
            if placement.role == Role::Door {
                open[hex] = true;
            }
        }
        // Target B: a wall blocker on every wall hex but a door's or an
        // interactive object's (crate notes, "Target B"), which blocks like
        // a wall strip; the approach pass below may open a few.
        let mut wall_hexes = Vec::new();
        let mut walls_on_doors = 0;
        let mut walls_on_objects = 0;
        // Wall hexes that nothing else blocks (the approach pass may open
        // them), and wall hexes left to an interactive object that does not
        // block (an item on a wall's hex: an approach may cross it).
        let mut wall_only = vec![false; HEXES];
        let mut object_walls = vec![false; HEXES];
        let painted_walls: BTreeSet<i32> = elevation
            .backdrop
            .as_ref()
            .map(|b| b.wall_hexes.iter().copied().collect())
            .unwrap_or_default();
        let interactive_hexes: BTreeSet<i32> = if elevation.backdrop.is_some() {
            placements
                .iter()
                .filter(|p| interactive_placement(p, interactive_keys))
                .map(|p| p.hex)
                .collect()
        } else {
            BTreeSet::new()
        };
        if let Some(backdrop) = &elevation.backdrop {
            let mut walls = backdrop.wall_hexes.clone();
            walls.sort_unstable();
            walls.dedup();
            for hex in walls {
                let h = hex as usize;
                if masks.as_ref().is_some_and(|m| !m.context[h]) {
                    continue;
                }
                if open[h] {
                    walls_on_doors += 1;
                    continue;
                }
                if interactive_hexes.contains(&hex) {
                    walls_on_objects += 1;
                    object_walls[h] = !blocked[h];
                    continue;
                }
                wall_only[h] = !blocked[h];
                blocked[h] = true;
                engine_blocked[h] = true;
                placement_blocks[h] = true;
                wall_hexes.push(hex);
            }
            options.protected_hexes.extend(wall_hexes.iter().copied());
        }
        // Furniture footprints (crate notes): every hex of the base blocks,
        // and no passage opens it.
        let footprints =
            crate::furniture::elevation_footprints(&frame, &input.options.footprints, &placements);
        let mut footprint_blocked = 0;
        for hex in &footprints.hexes {
            wall_only[*hex as usize] = false;
            object_walls[*hex as usize] = false;
            if !blocked[*hex as usize] {
                footprint_blocked += 1;
                blocked[*hex as usize] = true;
            }
        }
        if !footprints.hexes.is_empty() {
            options.protected_hexes.extend(footprints.hexes.iter());
        }
        // Usable objects never close a way (`BuildOptions::open_pinch_objects`).
        let mut placements = placements;
        if options.open_pinch_objects {
            let mut blockers_on: BTreeMap<i32, usize> = BTreeMap::new();
            for p in placements.iter() {
                if effective_blocking(p.role, p.blocking) {
                    *blockers_on.entry(p.hex).or_default() += 1;
                }
            }
            let slicer_blocked: BTreeSet<i32> = elevation.blocked_hexes.iter().copied().collect();
            let mut candidates: Vec<i32> = placements
                .iter()
                .filter(|p| {
                    p.role == Role::Scenery
                        && interactive_keys.contains(&p.reference)
                        && effective_blocking(p.role, p.blocking)
                        && blockers_on.get(&p.hex) == Some(&1)
                        && !footprints.hexes.contains(&p.hex)
                        && !slicer_blocked.contains(&p.hex)
                        && !wall_hexes.contains(&p.hex)
                })
                .map(|p| p.hex)
                .collect();
            candidates.sort_unstable();
            candidates.dedup();
            if !candidates.is_empty() {
                let mut relaxed = blocked.clone();
                for hex in &candidates {
                    relaxed[*hex as usize] = false;
                }
                let (ground, _) =
                    walk::verdicts(&frame, elevation.sampler, input.cells, &relaxed, &options);
                let walkable: Vec<bool> = ground.iter().map(|v| *v == Verdict::Walkable).collect();
                let taken: BTreeSet<i32> = input
                    .critters
                    .iter()
                    .filter(|c| !c.hidden)
                    .filter_map(|c| {
                        frame.hex_of_source(f64::from(c.position[0]), f64::from(c.position[1]))
                    })
                    .collect();
                let opened = pinch_objects(&walkable, &candidates, &taken);
                if !opened.is_empty() {
                    let mut names = Vec::new();
                    for p in placements.to_mut().iter_mut() {
                        if p.role == Role::Scenery
                            && opened.contains(&p.hex)
                            && interactive_keys.contains(&p.reference)
                        {
                            p.blocking = false;
                            names.push(format!("{} (hex {})", p.reference, p.hex));
                        }
                    }
                    for hex in &opened {
                        let h = *hex as usize;
                        blocked[h] = false;
                        engine_blocked[h] = false;
                        placement_blocks[h] = false;
                    }
                    notes.push(format!(
                        "{}{} usable objects written non-blocking: each was the only way between \
                         walkable ground on its sides: {}",
                        if multi_elevation && e > 0 {
                            format!("elevation {e}: ")
                        } else {
                            String::new()
                        },
                        names.len(),
                        names.join(", ")
                    ));
                }
            }
        }
        let (mut verdicts, mut stats) =
            walk::verdicts(&frame, elevation.sampler, input.cells, &blocked, &options);
        if options.coverage_bridges {
            let added = walk::bridge_coverage(
                &frame,
                elevation.sampler,
                input.cells,
                &blocked,
                &options,
                &mut verdicts,
                walk::BRIDGE_MAX_LENGTH,
            );
            stats.walkable += added.len();
            if !added.is_empty() {
                notes.push(format!(
                    "{}{} hexes bridge what the coverage rule cut apart: {added:?}",
                    if multi_elevation && e > 0 {
                        format!("elevation {e}: ")
                    } else {
                        String::new()
                    },
                    added.len()
                ));
            }
        }
        // Closed outside a hub plaza's hexes (`BuildOptions::walk_only`).
        if let Some(open) = options.walk_only.clone() {
            let mut clipped = 0usize;
            for (h, verdict) in verdicts.iter_mut().enumerate() {
                if open.contains(&(h as i32)) {
                    continue;
                }
                if *verdict == Verdict::Walkable {
                    clipped += 1;
                }
                *verdict = Verdict::OffGrid;
            }
            stats.walkable = stats.walkable.saturating_sub(clipped);
            options
                .protected_hexes
                .extend((0..HEXES as i32).filter(|h| !open.contains(h)));
            notes.push(format!(
                "{clipped} walkable hexes outside the plaza closed: painted as context, not \
                 walkable"
            ));
        }
        // Closed to the camera box: nothing outside it walks.
        if options.view_box_only {
            let mut clipped = 0usize;
            for (h, verdict) in verdicts.iter_mut().enumerate() {
                if inside_view_border(h as i32) {
                    continue;
                }
                if *verdict == Verdict::Walkable {
                    clipped += 1;
                }
                *verdict = Verdict::OffGrid;
            }
            stats.walkable = stats.walkable.saturating_sub(clipped);
            options
                .protected_hexes
                .extend((0..HEXES as i32).filter(|h| !inside_view_border(*h)));
            notes.push(format!(
                "{}{clipped} walkable hexes outside the camera box (the engine's view border) \
                 closed: painted as context, not walkable",
                if multi_elevation && e > 0 {
                    format!("elevation {e}: ")
                } else {
                    String::new()
                }
            ));
        }
        // SPEC-025 seamless borders on elevation 0: clip walkability to the
        // camera box except the 1-hex-outside exit-grid strip along each
        // joined cardinal edge where its inside neighbour walks and nothing
        // blocks the strip hex.
        if e == 0 && !input.options.seamless_borders.is_empty() {
            let mut keep_strip: BTreeSet<i32> = BTreeSet::new();
            for border in &input.options.seamless_borders {
                for strip_hex in border.side.strip_hexes() {
                    if let Some(inside) = border.side.inside_neighbor(strip_hex)
                        && verdicts[inside as usize] == Verdict::Walkable
                        && !blocked[strip_hex as usize]
                    {
                        keep_strip.insert(strip_hex);
                    }
                }
            }
            for (h, verdict) in verdicts.iter_mut().enumerate() {
                let hex = h as i32;
                if keep_strip.contains(&hex) {
                    *verdict = Verdict::Walkable;
                } else if !inside_view_border(hex) {
                    *verdict = Verdict::OffGrid;
                }
            }
            stats.walkable = verdicts.iter().filter(|v| **v == Verdict::Walkable).count();
            options.protected_hexes.extend(
                (0..HEXES as i32).filter(|h| !inside_view_border(*h) && !keep_strip.contains(h)),
            );
        }
        // Target B: every interactive object gets a walkable neighbour in
        // the elevation's main walkable component, opening wall hexes (and
        // only those) on the shortest way to it (crate notes, "Target B").
        let mut opened_for_approach = 0;
        let mut unreachable = Vec::new();
        let mut moved_for_reach = Vec::new();
        if elevation.backdrop.is_some() {
            let mut relaxed_blocked = blocked.clone();
            for (h, only) in wall_only.iter().enumerate() {
                if *only {
                    relaxed_blocked[h] = false;
                }
            }
            let (relaxed, _) = walk::verdicts(
                &frame,
                elevation.sampler,
                input.cells,
                &relaxed_blocked,
                &options,
            );
            // First through wall hexes whose ground walks once the blocker
            // goes; then, a short way, through any wall hex on the grid (the
            // edge of a desk or counter the navmesh leaves out).
            let strict: Vec<bool> = (0..HEXES)
                .map(|h| wall_only[h] && relaxed[h] == Verdict::Walkable)
                .collect();
            let loose: Vec<bool> = (0..HEXES)
                .map(|h| (wall_only[h] || object_walls[h]) && relaxed[h] != Verdict::OffGrid)
                .collect();
            // Last, a short way through any ground on the grid that nothing
            // blocks (water, a ledge the navmesh leaves out around a fixture
            // fenced off by the sealing border), never through a footprint or
            // the slicer's blocked hexes.
            let ground: Vec<bool> = (0..HEXES)
                .map(|h| {
                    loose[h]
                        || (!blocked[h]
                            && !matches!(verdicts[h], Verdict::Walkable | Verdict::OffGrid))
                })
                .collect();
            // A reference already reachable on a lower elevation (a storey's
            // copy of the one below) is not a target again.
            let targets: Vec<Target> = {
                let mut t: Vec<Target> = placements
                    .iter()
                    .filter(|p| p.role == Role::Door || interactive_placement(p, interactive_keys))
                    .filter(|p| !reached_refs.contains(&p.reference))
                    .map(|p| Target {
                        reference: p.reference.clone(),
                        hex: p.hex,
                        facing: input.options.approach_facing.get(&p.reference).copied(),
                        // A container's or an interactive furniture's
                        // own footprint (a desk, a bed) may open on its
                        // own approach.
                        own: if p.role == Role::Container || p.role == Role::Scenery {
                            footprints
                                .by_reference
                                .get(&p.reference)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            BTreeSet::new()
                        },
                        movable: p.role == Role::Item,
                        walls: walk::neighbours(p.hex)
                            .filter(|n| painted_walls.contains(n))
                            .collect(),
                    })
                    .collect();
                t.sort_by(|a, b| (a.hex, &a.reference).cmp(&(b.hex, &b.reference)));
                t.dedup_by_key(|t| t.hex);
                t
            };
            let outcome = open_approaches(
                &mut verdicts,
                &[
                    (&strict, APPROACH_MAX),
                    (&loose, APPROACH_LOOSE_MAX),
                    (&ground, APPROACH_GROUND_MAX),
                ],
                &targets,
            );
            for hex in &outcome.opened {
                let h = *hex as usize;
                blocked[h] = false;
                engine_blocked[h] = false;
                placement_blocks[h] = false;
            }
            opened_for_approach = outcome.opened.len();
            wall_hexes.retain(|h| !outcome.opened.contains(h));
            unreachable = outcome.unreachable;
            // An item closed in by furniture, with a walkable hex two steps
            // away: moved there, drawn where it was (crate notes, "Target B").
            if !outcome.moved.is_empty() {
                let grid = HexGrid::default();
                for (reference, from, to) in &outcome.moved {
                    let (Ok(a), Ok(b)) = (grid.hex_center(*from), grid.hex_center(*to)) else {
                        unreachable.push((reference.clone(), *from));
                        continue;
                    };
                    for p in placements.to_mut().iter_mut() {
                        if p.role == Role::Item && p.reference == *reference && p.hex == *from {
                            p.displacement[0] += (a[0] - b[0]) as i32;
                            p.displacement[1] += (a[1] - b[1]) as i32;
                            p.hex = *to;
                        }
                    }
                    moved_for_reach.push((reference.clone(), *from, *to));
                }
                for (_, from, _) in &moved_for_reach {
                    // The wall left open for it closes again, unless another
                    // interactive object still stands there.
                    let left = placements
                        .iter()
                        .any(|q| q.hex == *from && interactive_placement(q, interactive_keys));
                    let h = *from as usize;
                    if !left && painted_walls.contains(from) && !open[h] && !blocked[h] {
                        walls_on_objects -= 1;
                        blocked[h] = true;
                        engine_blocked[h] = true;
                        placement_blocks[h] = true;
                        verdicts[h] = Verdict::Blocked;
                        wall_hexes.push(*from);
                    }
                }
                wall_hexes.sort_unstable();
                wall_hexes.dedup();
            }
            for t in &targets {
                if !unreachable.iter().any(|(r, _)| *r == t.reference) {
                    reached_refs.insert(t.reference.clone());
                }
            }
            // A door is a way through. The source's navmesh often stops at
            // a door on both sides (the two floors are joined by a door
            // link, not by triangles), so the rooms behind interior doors
            // are islands. For every door, walkable ground of two
            // different components within DOOR_JOIN_REACH steps of it is
            // joined by the shortest way through hexes that near the door
            // nothing but a painted wall blocks (no footprint, no slicer
            // block, on the grid), at most DOOR_JOIN_MAX hexes.
            let doors: Vec<i32> = placements
                .iter()
                .filter(|p| p.role == Role::Door)
                .map(|p| p.hex)
                .collect();
            let mut through = BTreeSet::new();
            let slicer_blocked: BTreeSet<i32> = elevation.blocked_hexes.iter().copied().collect();
            for door in doors {
                let near = hexes_within(door, DOOR_JOIN_REACH);
                // The doorway itself: the slicer's wall outline may close
                // the hexes of the opening.
                let doorway = hexes_within(door, 2);
                let walks =
                    |h: i32, verdicts: &[Verdict]| verdicts[h as usize] == Verdict::Walkable;
                // Components of the walkable hexes near the door, by flood
                // over the whole elevation from each one. The flood is not
                // capped: a capped flood split one large component into
                // two groups and opened walls between them for nothing.
                let mut label: BTreeMap<i32, usize> = BTreeMap::new();
                let mut groups = 0usize;
                let mut seen = vec![false; HEXES];
                for &h in &near {
                    if !walks(h, &verdicts) || label.contains_key(&h) {
                        continue;
                    }
                    let mut stack = vec![h];
                    seen[h as usize] = true;
                    while let Some(x) = stack.pop() {
                        if near.contains(&x) {
                            label.insert(x, groups);
                        }
                        for n in walk::neighbours(x) {
                            if walks(n, &verdicts) && !seen[n as usize] {
                                seen[n as usize] = true;
                                stack.push(n);
                            }
                        }
                    }
                    groups += 1;
                }
                if groups < 2 {
                    continue;
                }
                // First through ground nothing blocks; then through painted
                // walls too (a frame snapped onto the doorstep).
                let passable = |h: i32, verdicts: &[Verdict], walls: bool| {
                    let i = h as usize;
                    near.contains(&h)
                        && verdicts[i] != Verdict::OffGrid
                        && !footprints.hexes.contains(&h)
                        && (!blocked[i]
                            || h == door
                            || (walls
                                && (wall_only[i]
                                    || (doorway.contains(&h)
                                        && slicer_blocked.contains(&h)
                                        && !placement_blocks[i]))))
                };
                // Join every other group to group 0 by a breadth-first way.
                for (g, walls) in (1..groups).flat_map(|g| [(g, false), (g, true)]) {
                    if !label.values().any(|l| *l == g) {
                        continue;
                    }
                    let starts: Vec<i32> = label
                        .iter()
                        .filter(|(_, l)| **l == 0)
                        .map(|(h, _)| *h)
                        .collect();
                    let mut parent: BTreeMap<i32, i32> = BTreeMap::new();
                    let mut queue: std::collections::VecDeque<i32> =
                        starts.iter().copied().collect();
                    for &h in &starts {
                        parent.insert(h, h);
                    }
                    let mut found = None;
                    while let Some(x) = queue.pop_front() {
                        if label.get(&x) == Some(&g) {
                            found = Some(x);
                            break;
                        }
                        for n in walk::neighbours(x) {
                            if parent.contains_key(&n) {
                                continue;
                            }
                            if label.get(&n) == Some(&g) || passable(n, &verdicts, walls) {
                                parent.insert(n, x);
                                queue.push_back(n);
                            }
                        }
                    }
                    let Some(mut x) = found else { continue };
                    let mut way = Vec::new();
                    while parent[&x] != x {
                        x = parent[&x];
                        if !walks(x, &verdicts) {
                            way.push(x);
                        }
                    }
                    if way.len() <= DOOR_JOIN_MAX {
                        for &h in &way {
                            verdicts[h as usize] = Verdict::Walkable;
                            through.insert(h);
                        }
                        for l in label.values_mut() {
                            if *l == g {
                                *l = 0;
                            }
                        }
                    }
                }
            }
            for &h in &through {
                let i = h as usize;
                if wall_only[i] || slicer_blocked.contains(&h) {
                    blocked[i] = false;
                    engine_blocked[i] = false;
                    placement_blocks[i] = false;
                }
            }
            wall_hexes.retain(|h| !through.contains(h));
            opened_for_approach += through.len();
            if !through.is_empty() {
                notes.push(format!(
                    "{}{} hexes opened through doors (the walkable ground of a door's two \
                     sides joined)",
                    if multi_elevation && e > 0 {
                        format!("elevation {e}: ")
                    } else {
                        String::new()
                    },
                    through.len()
                ));
            }
            if opened_for_approach > 0 {
                stats.walkable += opened_for_approach;
            }
        } else if options.open_object_approaches {
            // Whole-world non-backdrop maps: every placed door or interactive
            // object (e.g. a recessed console whose frame leaves a 1-hex
            // off-navmesh ring around it) gets at least one walkable neighbour
            // connected to the elevation's main component.
            let target_hexes: BTreeSet<i32> = placements
                .iter()
                .filter(|p| p.role == Role::Door || interactive_placement(p, interactive_keys))
                .map(|p| p.hex)
                .collect();
            let targets: Vec<Target> = {
                let mut t: Vec<Target> = placements
                    .iter()
                    .filter(|p| p.role == Role::Door || interactive_placement(p, interactive_keys))
                    .filter(|p| !reached_refs.contains(&p.reference))
                    .map(|p| Target {
                        reference: p.reference.clone(),
                        hex: p.hex,
                        facing: input.options.approach_facing.get(&p.reference).copied(),
                        own: if p.role == Role::Container || p.role == Role::Scenery {
                            footprints
                                .by_reference
                                .get(&p.reference)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            BTreeSet::new()
                        },
                        movable: false,
                        walls: BTreeSet::new(),
                    })
                    .collect();
                t.sort_by(|a, b| (a.hex, &a.reference).cmp(&(b.hex, &b.reference)));
                t.dedup_by_key(|t| t.hex);
                t
            };
            if !targets.is_empty() {
                // Pass 1: unblocked on-grid non-walkable ground (navmesh cutout
                // beside a console or fixture) inside the engine's view border.
                let unblocked_ground: Vec<bool> = (0..HEXES)
                    .map(|h| {
                        inside_view_border(h as i32)
                            && !blocked[h]
                            && !target_hexes.contains(&(h as i32))
                            && !matches!(verdicts[h], Verdict::Walkable | Verdict::OffGrid)
                    })
                    .collect();
                // Pass 2: any on-grid non-target hex inside the view border
                // (when a blocking prop or slicer footprint closes the last
                // step beside a console).
                let any_ground: Vec<bool> = (0..HEXES)
                    .map(|h| {
                        inside_view_border(h as i32)
                            && !target_hexes.contains(&(h as i32))
                            && !matches!(verdicts[h], Verdict::Walkable | Verdict::OffGrid)
                    })
                    .collect();
                let mut outcome = open_approaches(
                    &mut verdicts,
                    &[
                        (&unblocked_ground, APPROACH_GROUND_MAX),
                        (&any_ground, APPROACH_GROUND_MAX),
                    ],
                    &targets,
                );
                // Scripted or script-named teleport doors (`door_stands`, e.g.
                // a recessed elevator door whose navmesh sits 4-8 hexes away)
                // get a longer reach so a walker can always stand beside them.
                if !input.options.door_stands.is_empty() && !outcome.unreachable.is_empty() {
                    let unreached_set: BTreeSet<&str> = outcome
                        .unreachable
                        .iter()
                        .map(|(r, _)| r.as_str())
                        .collect();
                    let stand_targets: Vec<Target> = targets
                        .iter()
                        .filter(|t| {
                            unreached_set.contains(t.reference.as_str())
                                && input.options.door_stands.contains(&t.reference)
                        })
                        .cloned()
                        .collect();
                    if !stand_targets.is_empty() {
                        let extra = open_approaches(
                            &mut verdicts,
                            &[
                                (&unblocked_ground, APPROACH_MAX),
                                (&any_ground, APPROACH_MAX),
                            ],
                            &stand_targets,
                        );
                        outcome.opened.extend(extra.opened);
                        let now_unreached: BTreeSet<String> =
                            extra.unreachable.into_iter().map(|(r, _)| r).collect();
                        outcome.unreachable.retain(|(r, _)| {
                            !input.options.door_stands.contains(r) || now_unreached.contains(r)
                        });
                    }
                }
                if !outcome.opened.is_empty() {
                    for hex in &outcome.opened {
                        let h = *hex as usize;
                        blocked[h] = false;
                        engine_blocked[h] = false;
                        placement_blocks[h] = false;
                    }
                    for p in placements.to_mut().iter_mut() {
                        if outcome.opened.contains(&p.hex)
                            && p.role == Role::Scenery
                            && !target_hexes.contains(&p.hex)
                        {
                            p.blocking = false;
                        }
                    }
                    wall_hexes.retain(|h| !outcome.opened.contains(h));
                    opened_for_approach = outcome.opened.len();
                    stats.walkable += opened_for_approach;
                }
                unreachable = outcome.unreachable;
                for t in &targets {
                    if !unreachable.iter().any(|(r, _)| *r == t.reference) {
                        reached_refs.insert(t.reference.clone());
                    }
                }
            }
        }
        // A district walks only what it owns; other districts' ground is
        // remembered for the seams.
        let mut foreign = Vec::new();
        if let (Some(d), Some(m)) = (district, &masks) {
            foreign = vec![false; HEXES];
            for h in 0..HEXES {
                let walks = verdicts[h] == Verdict::Walkable;
                if m.owned[h] {
                    counts.owned_walkable += usize::from(walks);
                    continue;
                }
                if walks {
                    match m.owner[h] {
                        Some(k) if k == d.index => counts.clipped += 1,
                        Some(_) => {
                            counts.foreign += 1;
                            foreign[h] = true;
                        }
                        None => counts.unowned += 1,
                    }
                }
                verdicts[h] = Verdict::OffGrid;
            }
            stats.walkable = counts.owned_walkable;
            options
                .protected_hexes
                .extend((0..HEXES as i32).filter(|h| !m.owned[*h as usize]));
            if counts.clipped > d.max_clipped {
                return Err(BuildError::Input(format!(
                    "map {}, elevation {e}: {} walkable hexes of district {} of {} lie outside \
                     the engine's view border (at most {} allowed); fit its window with \
                     districts::plan_split or districts::fit_window",
                    input.map_name, counts.clipped, d.index, d.split.name, d.max_clipped
                )));
            }
        }
        let walkable: Vec<bool> = verdicts
            .iter()
            .map(|v| *v == walk::Verdict::Walkable)
            .collect();
        if stats.walkable == 0 && district.is_some() && e != entrance_elevation {
            notes.push(format!(
                "elevation {e}: this district owns no walkable ground here"
            ));
        } else if stats.walkable == 0 && options.view_box_only && e != entrance_elevation {
            notes.push(format!(
                "elevation {e}: no walkable ground inside the camera box; painted as context"
            ));
        } else if stats.walkable == 0 {
            return Err(if single {
                BuildError::NoWalkableHex
            } else {
                BuildError::Input(format!(
                    "map {}, elevation {e}: no hex is walkable",
                    input.map_name
                ))
            });
        }
        let prefix = if multi_elevation && e > 0 {
            format!("elevation {e}: ")
        } else {
            String::new()
        };
        if let Some(interior) = &elevation.interior {
            let [low, high] = interior.band();
            notes.push(format!(
                "{prefix}interior demo: walkable ground is the navmesh from z {low:.0} to \
                 {high:.0} ({} of {} triangles; {} on other levels ignored)",
                stats.triangles_rasterized, stats.triangles, stats.triangles_off_level
            ));
        } else if let Some(level) = &elevation.level {
            notes.push(format!(
                "{prefix}exterior level {}: walkable ground is its {} of {} navmesh triangles{}",
                level.level,
                stats.triangles_rasterized,
                stats.triangles,
                if level.level == 0 && stats.slope_only > 0 {
                    format!(", and {} hexes judged by slope alone", stats.slope_only)
                } else {
                    String::new()
                }
            ));
        } else if stats.triangles == 0 {
            notes.push(format!(
                "{prefix}no exterior cell of the window has a navmesh: walkability is the slope \
                 test alone"
            ));
        } else if stats.slope_only > 0 {
            notes.push(format!(
                "{prefix}{} hexes lie in cells without a navmesh and were judged by slope alone",
                stats.slope_only
            ));
        }
        // Doors.
        let convert = match mode {
            DoorMode::Isolated => false,
            DoorMode::Stubs => !interior_map,
            DoorMode::Linked => true,
        };
        let (doors, skipped, unknown_doors, through_doors) = if convert {
            let back = |teleport: &mir::TeleportDoc, cell: &mir::CellRef| {
                if mode == DoorMode::Linked {
                    references
                        .get(&teleport.door.to_string())
                        .and_then(|door| door.teleport.as_ref())
                        .map(|t| t.position)
                        .or_else(|| crate::exits::interior_back(input.cells, teleport, cell))
                } else {
                    crate::exits::interior_back(input.cells, teleport, cell)
                }
            };
            // A door hidden at the start that leads to another map of the
            // layer has its exit too; what shows and hides the door parks
            // and fetches it (contracts 14.140). The doors that are there
            // choose their hexes first.
            let late: Vec<Placement> = hidden_placements
                .iter()
                .filter(|p| {
                    p.role == Role::Door
                        && hub.is_none_or(|h| !h.town_doors.contains(&p.reference))
                        && references
                            .get(&p.reference)
                            .and_then(|r| r.teleport.as_ref()?.cell.as_ref())
                            .is_some_and(|cell| {
                                classify(mode, interior_map, index, cell) == Ok(DoorKind::Link)
                            })
                })
                .cloned()
                .collect();
            crate::exits::door_grids(
                &frame,
                &placements,
                &late,
                input.cells,
                &verdicts,
                options.door_reach,
                hub.is_some(),
                !single,
                &options.door_stands,
                |placement, cell| match hub {
                    Some(h)
                        if h.town_doors.contains(&placement.reference)
                            || h.town_cells.contains(&cell.form.to_string()) =>
                    {
                        Ok(DoorKind::Town)
                    }
                    _ => classify(mode, interior_map, index, cell),
                },
                back,
            )
        } else {
            (Vec::new(), Vec::new(), 0, Vec::new())
        };
        for door in &through_doors {
            notes.push(format!(
                "{prefix}door {door}: its exit grid stands on the only walk past the door (no way \
                 around it)"
            ));
        }
        for door in &doors {
            if let Some(note) = &door.fallback_note {
                notes.push(format!("{prefix}{note}"));
            }
        }
        if unknown_doors > 0 {
            notes.push(format!(
                "{prefix}{unknown_doors} door placements name references the cells do not hold; \
                 they are plain doors"
            ));
        }
        let door_hexes: BTreeSet<i32> = placements
            .iter()
            .filter(|placement| placement.role == Role::Door)
            .map(|placement| placement.hex)
            .collect();
        // Seam grids: owned walkable hexes next to another district's
        // walkable ground, unless a door or a door's grid takes them.
        let mut seam_grids = Vec::new();
        if let Some(m) = &masks {
            let door_grids: BTreeSet<i32> =
                doors.iter().flat_map(|d| d.grid.iter().copied()).collect();
            for hex in 0..HEXES as i32 {
                let h = hex as usize;
                if !walkable[h] || open[h] || islands::on_border(hex) || door_grids.contains(&hex) {
                    continue;
                }
                let to = walk::neighbours(hex)
                    .filter(|n| foreign[*n as usize])
                    .filter_map(|n| m.owner[n as usize])
                    .min();
                if let Some(to) = to {
                    seam_grids.push((hex, to));
                }
            }
        }
        let cover = Cover::new(elevation.art, &placements);
        let inner_doors = if hub.is_some() {
            crate::exits::inner_doors(&placements, input.cells)
        } else {
            BTreeSet::new()
        };
        elevations.push(ElevationPlan {
            inner_doors,
            input: elevation,
            options,
            placements,
            hidden_placements,
            engine_blocked,
            open,
            placement_blocks,
            verdicts,
            stats,
            walkable,
            door_hexes,
            cover,
            doors,
            stair_grids: Vec::new(),
            door_exits: Vec::new(),
            links: Vec::new(),
            town_exits: Vec::new(),
            arrivals: Vec::new(),
            skipped,
            passages: Vec::new(),
            islands_left: Vec::new(),
            closed: Vec::new(),
            perches: Vec::new(),
            placed_before_closing: None,
            moved_off_links: 0,
            opened: BTreeSet::new(),
            ways: BTreeSet::new(),
            closed_ways: Vec::new(),
            border: Vec::new(),
            entrance: None,
            spots: Vec::new(),
            hidden_spots: Vec::new(),
            skipped_critters: Vec::new(),
            places_off_cuts: crate::PlaceCutCounts::default(),
            footprints,
            footprint_blocked,
            wall_hexes,
            walls_on_doors,
            walls_on_objects,
            opened_for_approach,
            unreachable,
            moved_for_reach,
            reached_elsewhere: Vec::new(),
            seam_grids,
            owned: masks.as_ref().map(|m| m.owned.clone()),
            blank_squares: {
                let mut squares = if elevation.backdrop.is_some() {
                    None
                } else {
                    blank_squares.clone()
                };
                if e == 0 && !input.options.seamless_borders.is_empty() {
                    let sq = squares.get_or_insert_with(|| vec![false; 10_000]);
                    for (square, slot) in sq.iter_mut().enumerate() {
                        if input
                            .options
                            .seamless_borders
                            .iter()
                            .any(|b| b.side.is_outside_skirt_square(square))
                        {
                            *slot = true;
                        }
                    }
                }
                squares
            },
            context_refs,
            district_counts: counts,
        });
    }
    // A reference reached on any elevation of the map (a storey's copy of
    // another) is not listed as unreachable on the others; it is listed
    // apart (crate notes, "Target B").
    for plan in &mut elevations {
        let (elsewhere, still): (Vec<_>, Vec<_>) = std::mem::take(&mut plan.unreachable)
            .into_iter()
            .partition(|(r, _)| reached_refs.contains(r));
        plan.unreachable = still;
        plan.reached_elsewhere = elsewhere;
    }
    interactive.matched = matched.len();
    // Doors listed instead of converted.
    let listing = match mode {
        DoorMode::Isolated => true,
        DoorMode::Stubs => interior_map,
        DoorMode::Linked => false,
    };
    let mut listed = Vec::new();
    if listing {
        let lists: Vec<&[Placement]> = input.elevations.iter().map(|e| e.placements).collect();
        listed = listed_doors(input.cells, interior_map, &lists);
        let why = match (mode, interior_map) {
            (DoorMode::Isolated, true) => "not converted on an interior demo",
            (DoorMode::Isolated, false) => "not converted on an isolated layer",
            _ => "not converted: door links are off (LayerOptions::link_doors)",
        };
        let skipped: Vec<SkippedTeleport> = listed
            .iter()
            .map(|door| SkippedTeleport {
                door: door.door.clone(),
                reason: format!(
                    "{why}{}",
                    match (&door.destination_editor_id, &door.destination) {
                        (Some(id), _) => format!(" (it leads to {id})"),
                        (None, Some(form)) => format!(" (it leads to {form})"),
                        (None, None) => String::new(),
                    }
                ),
            })
            .collect();
        elevations[0].skipped = skipped;
    }
    let window = &input.window;
    let window_centre = [
        f64::from(window.x_west) + f64::from(window.size) / 2.0,
        f64::from(window.y_north) - f64::from(window.size) / 2.0,
    ];
    let hub_near = hub
        .and_then(|h| h.entrance_near)
        .filter(|p| p.iter().all(|v| v.is_finite()));
    let entrance_near = input.elevations[entrance_elevation]
        .interior
        .as_ref()
        .map(|interior| match hub_near.or(interior.entrance_near) {
            Some(p) => ([f64::from(p[0]), f64::from(p[1])], true),
            None => (
                walk::navmesh_centre(input.cells, interior)
                    .map_or(window_centre, |p| [f64::from(p[0]), f64::from(p[1])]),
                false,
            ),
        });
    let exterior_entrance = hub
        .and_then(|h| h.entrance_near)
        .or(input.options.entrance_near)
        .filter(|p| p.iter().all(|v| v.is_finite()))
        .filter(|_| input.elevations[entrance_elevation].interior.is_none())
        .map(|p| [f64::from(p[0]), f64::from(p[1])]);
    let exterior_levels: Vec<Option<&crate::ExteriorLevel>> =
        input.elevations.iter().map(|e| e.level.as_ref()).collect();
    let level_geometry = crate::levels::LevelGeometry::new(input.cells, &exterior_levels);
    let legacy_level_geometry = level_geometry
        .as_ref()
        .and_then(|_| LegacyLevelGeometry::new(input.cells, &exterior_levels));
    let (critter_elevation, mut critter_radius, levels) = assign_critters(
        input,
        &frame,
        &elevations,
        entrance_elevation,
        level_geometry
            .as_ref()
            .map(|g| (g, legacy_level_geometry.as_ref())),
        &mut notes,
    );
    // A district places only the critters standing on its ground.
    let mut critter_foreign = vec![false; input.critters.len()];
    // A hub pocket places only the critters of its own level.
    if let Some(pocket) = pocket {
        for (i, critter) in input.critters.iter().enumerate() {
            if let Some(level) = pocket.owner.get(&critter.reference)
                && *level != pocket.level
            {
                critter_foreign[i] = true;
                critter_radius[i] = Err(format!("placed by the pocket of level {level}"));
                hub_dropped.push(format!("{} (level {level})", critter.reference));
            }
        }
    }
    hub_dropped.sort();
    hub_dropped.dedup();
    let district = district.map(|d| {
        let mut other_critters = Vec::new();
        for (i, critter) in input.critters.iter().enumerate() {
            let p = [
                f64::from(critter.position[0]),
                f64::from(critter.position[1]),
            ];
            let owner = d.split.owner_of(p);
            if owner != Some(d.index) {
                critter_foreign[i] = true;
                critter_radius[i] = Err(format!(
                    "placed by district {} of {}",
                    owner.map_or("none".to_owned(), |k| k.to_string()),
                    d.split.name
                ));
                other_critters.push(critter.reference.clone());
            }
        }
        let m = masks.as_ref().expect("masks with a district");
        DistrictState {
            build: d.clone(),
            owned_hexes: m.owned.iter().filter(|o| **o).count(),
            context_hexes: m.context.iter().filter(|c| **c).count(),
            blanked_squares: blank_squares
                .as_ref()
                .map_or(0, |b| b.iter().filter(|b| **b).count()),
            other_critters,
        }
    });
    // Who stands at the window's edge is placed last ([`crate::edge`]).
    for person in &input.options.edge_people {
        for (i, critter) in input.critters.iter().enumerate() {
            if critter.reference == person.reference {
                critter_foreign[i] = true;
                critter_radius[i] = Err(OTHER_ELEVATION.to_owned());
            }
        }
    }
    Ok(MapPlan {
        input,
        stem,
        number,
        frame,
        elevations,
        entrance_elevation,
        interactive,
        notes,
        listed_doors: listed,
        critter_elevation,
        critter_radius,
        levels,
        window_centre,
        entrance_near,
        exterior_entrance,
        level_geometry,
        legacy_level_geometry,
        district,
        critter_foreign,
        routes: None,
        hub_dropped,
        cut_off: Vec::new(),
    })
}

/// What a door into `cell` becomes on a map of this kind.
fn classify(
    mode: DoorMode,
    interior_map: bool,
    index: &CellIndex,
    cell: &mir::CellRef,
) -> Result<DoorKind, String> {
    let inside = cell.location == mir::CellLocation::Interior;
    if mode == DoorMode::Linked && index.cells.contains_key(&cell.form.to_string()) {
        return Ok(DoorKind::Link);
    }
    match (inside, interior_map) {
        (true, false) => Ok(DoorKind::Stub),
        (false, false) => Err(format!(
            "a teleport to another exterior position ({}); not converted in this pass",
            cell.form
        )),
        (_, true) => Err(format!(
            "it leads outside the build ({}{}); not converted on an interior map",
            cell.form,
            cell.editor_id
                .as_ref()
                .map_or(String::new(), |id| format!(", {id}"))
        )),
    }
}

/// Per critter: the elevation whose pass places (or skips) it, its search
/// radius or why it is skipped, and its level (crate notes, "Layers"). On an
/// exterior map of levels, every critter the match before height bounds
/// ([`LegacyLevelGeometry`]) put on another elevation is noted.
fn assign_critters(
    input: &MapInput,
    frame: &walk::Frame,
    elevations: &[ElevationPlan<'_>],
    entrance_elevation: usize,
    geometry: Option<(&crate::levels::LevelGeometry, Option<&LegacyLevelGeometry>)>,
    notes: &mut Vec<String>,
) -> (Vec<usize>, Vec<Result<i32, String>>, Vec<CritterLevel>) {
    if let Some((geometry, legacy)) = geometry {
        // An exterior map of levels: the elevation whose surface the
        // reference stands on.
        let positions: BTreeMap<String, [f32; 3]> = input
            .cells
            .iter()
            .filter(|cell| !cell.is_interior())
            .flat_map(|cell| cell.references.iter())
            .map(|r| (r.form.to_string(), r.transform.position))
            .collect();
        let mut elevation_of = Vec::new();
        let mut radius = Vec::new();
        let mut levels = Vec::new();
        for critter in input.critters {
            let point = positions.get(&critter.reference).copied().or_else(|| {
                critter
                    .z
                    .map(|z| [critter.position[0], critter.position[1], z])
            });
            let at = point.and_then(|p| geometry.elevation_of(p));
            let chosen = at.unwrap_or(entrance_elevation);
            if let (Some(legacy), Some(p)) = (legacy, point) {
                let old = legacy.elevation_of(p).unwrap_or(entrance_elevation);
                if old != chosen {
                    notes.push(format!(
                        "level assignment: critter {} (z {:.0}) moved from elevation {old} to \
                         elevation {chosen} (height-bounded surface match)",
                        critter.reference, p[2]
                    ));
                }
            }
            elevation_of.push(chosen);
            radius.push(Ok(critters::CRITTER_RADIUS));
            levels.push(if at.is_some() {
                CritterLevel::Floor
            } else {
                CritterLevel::Unknown
            });
        }
        return (elevation_of, radius, levels);
    }
    let bands: Vec<(usize, &InteriorBuild)> = input
        .elevations
        .iter()
        .enumerate()
        .filter_map(|(e, elevation)| elevation.interior.as_ref().map(|i| (e, i)))
        .collect();
    let mut elevation_of = Vec::new();
    let mut radius = Vec::new();
    let mut levels = Vec::new();
    if bands.is_empty() {
        for _ in input.critters {
            elevation_of.push(0);
            radius.push(Ok(critters::CRITTER_RADIUS));
        }
        return (elevation_of, radius, levels);
    }
    let positions: BTreeMap<String, [f32; 3]> = input
        .cells
        .iter()
        .filter(|cell| cell.is_interior())
        .flat_map(|cell| cell.references.iter())
        .map(|r| (r.form.to_string(), r.transform.position))
        .collect();
    for critter in input.critters {
        let pos = positions.get(&critter.reference).copied().or_else(|| {
            critter
                .z
                .map(|z| [critter.position[0], critter.position[1], z])
        });
        match pos {
            None => {
                elevation_of.push(entrance_elevation);
                radius.push(Ok(critters::CRITTER_RADIUS));
                levels.push(CritterLevel::Unknown);
            }
            Some([x, y, z]) => {
                if let Some(e) = pick_interior_band(&bands, x, y, z, |e, radius| {
                    frame
                        .hex_of_source(f64::from(x), f64::from(y))
                        .is_some_and(|hex| has_walkable_near(&elevations[e].walkable, hex, radius))
                }) {
                    elevation_of.push(e);
                    radius.push(Ok(critters::CRITTER_RADIUS));
                    levels.push(CritterLevel::Floor);
                    continue;
                }
                let distance = |band: &InteriorBuild| {
                    let [low, high] = band.band_at(x, y);
                    if z < low { low - z } else { z - high }
                };
                let (e, band) = bands
                    .iter()
                    .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)).then(a.0.cmp(&b.0)))
                    .copied()
                    .expect("a band");
                elevation_of.push(e);
                levels.push(CritterLevel::Other(z));
                if band.clamp_levels {
                    radius.push(Ok(band.clamp_radius));
                } else {
                    let [low, high] = band.band_at(x, y);
                    radius.push(Err(if bands.len() == 1 {
                        format!(
                            "on another level: it stands at z {z:.0}, the floor level is z \
                             {low:.0} to {high:.0} (InteriorBuild::clamp_levels places it anyway)"
                        )
                    } else {
                        format!(
                            "on another level: it stands at z {z:.0}, outside every floor level; \
                             the nearest is elevation {e}, z {low:.0} to {high:.0} \
                             (InteriorBuild::clamp_levels places it anyway)"
                        )
                    }));
                }
            }
        }
    }
    (elevation_of, radius, levels)
}

/// Whether `walkable` contains at least one walkable hex within `radius` hex
/// steps of `start`.
fn has_walkable_near(walkable: &[bool], start: i32, radius: i32) -> bool {
    if walkable.get(start as usize).copied().unwrap_or(false) {
        return true;
    }
    let mut seen = BTreeSet::from([start]);
    let mut queue = std::collections::VecDeque::from([(start, 0i32)]);
    while let Some((hex, dist)) = queue.pop_front() {
        if dist >= radius {
            continue;
        }
        for next in walk::neighbours(hex) {
            if walkable.get(next as usize).copied().unwrap_or(false) {
                return true;
            }
            if seen.insert(next) {
                queue.push_back((next, dist + 1));
            }
        }
    }
    false
}

/// Reach (hex steps) below which an overlapping lower interior storey still
/// counts as the same split-level hall rather than a separate wing:
/// `HIDDEN_CRITTER_RADIUS + CRITTER_RADIUS` (32 hexes). Split-level rooms with
/// sunken pits stay in their elevation order, while separate wings whose floor
/// only exists on a higher elevation land on that wing's elevation.
const SEPARATE_WING_RADIUS: i32 = 4 * critters::CRITTER_RADIUS;

/// Chooses the interior elevation for a critter at `(x, y, z)` among bands
/// containing it. When multiple storeys' height bands overlap, keeps the
/// first matching elevation in elevation order that has walkable ground
/// within `band.clamp_radius.max(SEPARATE_WING_RADIUS)` hex steps of `(x, y)`
/// (so split-level halls with sunken pits keep their existing elevation order,
/// while a separate wing whose floor only exists on a higher elevation lands
/// on that wing's elevation), falling back to the first matching elevation
/// when none does.
fn pick_interior_band(
    bands: &[(usize, &InteriorBuild)],
    x: f32,
    y: f32,
    z: f32,
    mut near_walkable: impl FnMut(usize, i32) -> bool,
) -> Option<usize> {
    let matching: Vec<(usize, &InteriorBuild)> = bands
        .iter()
        .copied()
        .filter(|(_, band)| band.in_band_at(x, y, z))
        .collect();
    match matching.as_slice() {
        [] => None,
        [(e, _)] => Some(*e),
        many => many
            .iter()
            .find(|&&(e, band)| near_walkable(e, band.clamp_radius.max(SEPARATE_WING_RADIUS)))
            .or_else(|| many.first())
            .map(|&(e, _)| e),
    }
}

/// The walkability pass's own grid, before any passage.
pub(crate) fn walkable_before(verdicts: &[Verdict]) -> Vec<bool> {
    verdicts
        .iter()
        .map(|v| *v == walk::Verdict::Walkable)
        .collect()
}

/// A marker for critters another elevation's pass handles.
const OTHER_ELEVATION: &str = "\u{0}other elevation";

/// The hexes of elevation `e` scripts send the player to
/// ([`BuildOptions::arrival_markers`]).
fn arrival_markers(plan: &MapPlan, e: usize) -> BTreeSet<i32> {
    plan.input
        .options
        .arrival_markers
        .iter()
        .filter(|(elevation, _)| usize::from(*elevation) == e)
        .map(|(_, hex)| *hex)
        .collect()
}

/// The critters of elevation `e` placed on `walkable` clear of `reserved`.
fn place_on(
    plan: &MapPlan,
    e: usize,
    walkable: &[bool],
    reserved: &BTreeSet<i32>,
) -> (Vec<Spot>, Vec<SkippedCritter>) {
    let radius = |index: usize| {
        if plan.critter_elevation[index] != e || plan.input.critters[index].hidden {
            Err(OTHER_ELEVATION.to_owned())
        } else {
            plan.critter_radius[index].clone()
        }
    };
    let (spots, skipped) = critters::place(
        &plan.frame,
        plan.input.critters,
        walkable,
        reserved,
        radius,
        plan.input.options.place_every_critter,
        &arrival_markers(plan, e),
    );
    let skipped = skipped
        .into_iter()
        .filter(|s| {
            plan.critter_elevation[s.index] == e
                && !plan.input.critters[s.index].hidden
                && !plan.critter_foreign[s.index]
        })
        .collect();
    (spots, skipped)
}

/// How far (hex steps) a hidden critter looks for a walkable hex: three
/// times a visible critter's reach, since a presence copy's package
/// location may lie outside what the map draws.
pub(crate) const HIDDEN_CRITTER_RADIUS: i32 = 3 * critters::CRITTER_RADIUS;

/// Hexes on elevation `e` that people need to reach: exits, arrivals,
/// entrance, arrival markers, doors, containers, items, and interactive
/// scenery.
pub(crate) fn elevation_needed_hexes(plan: &MapPlan, e: usize) -> BTreeSet<i32> {
    let elevation = &plan.elevations[e];
    let mut needed = elevation.grid_hexes();
    needed.extend(elevation.arrival_hexes());
    if e == plan.entrance_elevation
        && let Some(entry) = plan.entrance_hex()
    {
        needed.insert(entry);
    }
    let ground = crate::walk::without_rim(&elevation.walkable);
    for a in arrival_markers(plan, e) {
        needed.insert(crate::walk::inward(a, &ground));
    }
    needed.extend(elevation.door_hexes.iter().copied());
    for p in elevation.placements.iter() {
        if matches!(p.role, Role::Door | Role::Container | Role::Item)
            || interactive_placement(p, &plan.input.options.interactive)
        {
            needed.insert(p.hex);
        }
    }
    needed
}

/// Phase C, third part: the hidden critters of every elevation, after the
/// visible ones and everything that moves them (passages, closing,
/// clearance). Each takes the nearest walkable hex ([`critters::place`])
/// clear of what visible critters are kept from, of the keep-clear hexes
/// of links, and of the visible critters themselves.
pub(crate) fn place_hidden_critters(plan: &mut MapPlan) {
    if !plan.input.critters.iter().any(|c| c.hidden) {
        return;
    }
    for e in 0..plan.elevations.len() {
        let mut reserved = critter_reserved(plan, e);
        reserved.extend(plan.elevations[e].spots.iter().map(|s| s.hex));
        let occupied_living: BTreeSet<i32> = plan.elevations[e]
            .spots
            .iter()
            .filter(|s| !plan.input.critters[s.index].dead)
            .map(|s| s.hex)
            .collect();
        let floor_needed = elevation_needed_hexes(plan, e);
        let walkable = &plan.elevations[e].walkable;
        let radius = |index: usize| {
            let critter = &plan.input.critters[index];
            if plan.critter_elevation[index] != e || !critter.hidden || plan.critter_foreign[index]
            {
                Err(OTHER_ELEVATION.to_owned())
            } else {
                Ok(HIDDEN_CRITTER_RADIUS)
            }
        };
        let (spots, skipped, cut_counts, cut_notes) = critters::place_with_occupied(
            &plan.frame,
            plan.input.critters,
            walkable,
            walkable,
            &reserved,
            &occupied_living,
            &floor_needed,
            radius,
            plan.input.options.place_every_critter,
            &arrival_markers(plan, e),
        );
        let spots = company_apart(plan, e, spots, &reserved);
        let skipped: Vec<SkippedCritter> = skipped
            .into_iter()
            .filter(|s| {
                plan.critter_elevation[s.index] == e
                    && plan.input.critters[s.index].hidden
                    && !plan.critter_foreign[s.index]
            })
            .collect();
        plan.elevations[e].hidden_spots = spots;
        plan.elevations[e].skipped_critters.extend(skipped);
        plan.elevations[e].places_off_cuts.add(cut_counts);
        for note in cut_notes {
            plan.notes.push(format!("elevation {e}: {note}"));
        }
    }
}

/// Who stands here for somebody else ([`CritterPlacement::with`]) takes the
/// nearest free hex that is not next to one who is followed, and that, with
/// the others so placed, cuts nothing off the ground of the one it follows: a
/// critter walks round nobody, so six of them round a leader hold it for good
/// (contracts 14.127). Without such a hex within reach it keeps its own.
fn company_apart(
    plan: &MapPlan,
    e: usize,
    mut spots: Vec<critters::Spot>,
    reserved: &BTreeSet<i32>,
) -> Vec<critters::Spot> {
    let critter = |spot: &critters::Spot| &plan.input.critters[spot.index];
    let followed: BTreeSet<&str> = plan
        .input
        .critters
        .iter()
        .filter_map(|c| c.with.as_deref())
        .collect();
    if followed.is_empty() {
        return spots;
    }
    let ground = walk::without_rim(&plan.elevations[e].walkable);
    // Where everybody stands who does not move here, by reference.
    let mut at: BTreeMap<&str, i32> = plan.elevations[e]
        .spots
        .iter()
        .chain(spots.iter().filter(|s| critter(s).with.is_none()))
        .map(|s| (critter(s).reference.as_str(), s.hex))
        .collect();
    let mut company: BTreeSet<i32> = BTreeSet::new();
    for i in 0..spots.len() {
        let me = critter(&spots[i]);
        let Some(leader) = me.with.as_deref() else {
            continue;
        };
        let followed_too = followed.contains(me.reference.as_str());
        let own = spots[i].hex;
        let taken: BTreeSet<i32> = (0..spots.len())
            .filter(|j| *j != i)
            .map(|j| spots[j].hex)
            .collect();
        let origin = at.get(leader).copied().unwrap_or(own);
        let next_to = |hex: i32| {
            walk::neighbours(hex).any(|n| {
                at.iter().any(|(r, h)| *h == n && followed.contains(r))
                    || (followed_too && company.contains(&n))
            })
        };
        let reached = |with: Option<i32>| {
            walk::reachable(origin, |h| {
                h == origin || ground[h as usize] && !company.contains(&h) && Some(h) != with
            })
        };
        let size = |reached: &[bool]| reached.iter().filter(|b| **b).count();
        let all = reached(None);
        let found = (1..=critters::CRITTER_RADIUS).find_map(|r| {
            let mut ring: Vec<i32> = crate::exits::hexes_around(origin, r, true);
            ring.sort_unstable();
            ring.into_iter().find(|h| {
                all[*h as usize]
                    && ground[*h as usize]
                    && !reserved.contains(h)
                    && !taken.contains(h)
                    && !next_to(*h)
                    && size(&reached(Some(*h))) + 1 == size(&all)
            })
        });
        if let Some(hex) = found {
            let [x, y] = me.position.map(f64::from);
            let target = plan.frame.tile_of_source(x, y);
            spots[i].hex = hex;
            if let (Some(from), Some(c)) = (
                plan.frame.hex_of_tile(target),
                plan.frame.hex_centre_tile(hex),
            ) {
                let far = (c[0] - target[0]).hypot(c[1] - target[1]);
                spots[i].steps = HexGrid::lattice_distance(from, hex).unwrap_or(0);
                spots[i].moved = far * plan.frame.tile_units();
            }
        }
        company.insert(spots[i].hex);
        at.insert(me.reference.as_str(), spots[i].hex);
    }
    spots
}

/// Whether `entry_hexes` (stairs, door exit grids, or arrivals) touch at least
/// one walkable component distinct from `main` (a disconnected secondary entry
/// wing).
fn has_secondary_entry_wing(
    walkable: &[bool],
    hub: Option<i32>,
    entry_hexes: impl IntoIterator<Item = i32>,
) -> bool {
    let comps = crate::islands::components(|h| walkable[h as usize]);
    let Some((_, main)) = hub
        .and_then(|hex| comps.of(hex).map(|id| (hex, id)))
        .or_else(|| comps.first_hex(0).map(|hex| (hex, 0)))
    else {
        return false;
    };
    entry_hexes
        .into_iter()
        .any(|hex| comps.of(hex).is_some_and(|id| id != main))
}

/// Whether `elevation` has at least one stair, door exit grid, or arrival on a
/// walkable component distinct from `main` (a disconnected secondary entry wing).
fn elevation_has_secondary_entry_wing(elevation: &ElevationPlan<'_>, hub: Option<i32>) -> bool {
    has_secondary_entry_wing(
        &elevation.walkable,
        hub,
        elevation
            .grid_hexes()
            .into_iter()
            .chain(elevation.arrival_hexes()),
    )
}

/// Phase C, first half: per elevation, join the islands holding exits,
/// arrivals and critters to the largest component, lay the sealing border,
/// and choose the entrance on the entrance elevation.
pub(crate) fn reconnect(plan: &mut MapPlan, m: usize) -> Result<(), BuildError> {
    // An exterior entrance target (crate notes, "Entrance"): the entrance
    // elevation's islands join the component nearest it.
    let target = plan.exterior_entrance;
    let hubs: Vec<Option<i32>> = (0..plan.elevations.len())
        .map(|e| match target {
            Some(t) if e == plan.entrance_elevation => {
                let at = plan.frame.tile_of_source(t[0], t[1]);
                walk::nearest_walkable(
                    &plan.frame,
                    &plan.elevations[e].walkable,
                    at,
                    &plan.elevations[e].grid_hexes(),
                )
            }
            _ => None,
        })
        .collect();
    // No passage leads round a thing that closes a way.
    let mut sides = crate::closers::sides(plan, m);
    for e in 0..plan.elevations.len() {
        let hub = hubs[e];
        let provisional: Vec<(String, i32)> = if plan.input.critters.is_empty() {
            Vec::new()
        } else {
            let elevation = &plan.elevations[e];
            let mut reserved = elevation.grid_hexes();
            reserved.extend(elevation.arrival_hexes());
            reserved.extend(&elevation.door_hexes);
            reserved.extend(crate::clearance::elevation_keep_clear(elevation));
            let (visible_spots, _) = place_on(plan, e, &elevation.walkable, &reserved);
            let mut out: Vec<(String, i32)> = visible_spots
                .iter()
                .map(|spot| (plan.input.critters[spot.index].reference.clone(), spot.hex))
                .collect();
            // Multi-wing interior storeys (`bridge_link_islands`): hidden
            // critters placed directly on a local island (e.g. an enable-group
            // target enabled mid-quest in a pocket beside a secondary entry
            // wing) also register their island so narrow gaps bridge to it.
            // Single-wing and exterior maps keep sealed hidden-NPC closets closed.
            if elevation.options.bridge_link_islands
                && elevation.options.interior.is_some()
                && plan.input.critters.iter().any(|c| c.hidden)
                && elevation_has_secondary_entry_wing(elevation, hub)
            {
                reserved.extend(visible_spots.iter().map(|s| s.hex));
                let radius = |index: usize| {
                    let critter = &plan.input.critters[index];
                    if plan.critter_elevation[index] != e
                        || !critter.hidden
                        || plan.critter_foreign[index]
                    {
                        Err(OTHER_ELEVATION.to_owned())
                    } else {
                        Ok(critters::CRITTER_RADIUS)
                    }
                };
                let (hidden_spots, _) = critters::place(
                    &plan.frame,
                    plan.input.critters,
                    &elevation.walkable,
                    &reserved,
                    radius,
                    false,
                    &arrival_markers(plan, e),
                );
                out.extend(
                    hidden_spots
                        .into_iter()
                        .map(|spot| (plan.input.critters[spot.index].reference.clone(), spot.hex)),
                );
            }
            out
        };
        let frame = &plan.frame;
        let cells = plan.input.cells;
        let elevation = &mut plan.elevations[e];
        let links: Vec<(String, Vec<i32>)> = elevation
            .links
            .iter()
            .map(|l| {
                (
                    match l.kind {
                        LinkKind::Door => format!("exit {}", l.from),
                        LinkKind::Stairs => format!("stairs {}", l.from),
                        LinkKind::Seam => format!("seam {}", l.from),
                    },
                    l.grid.clone(),
                )
            })
            .chain(
                elevation
                    .town_exits
                    .iter()
                    .map(|t| (format!("town map {}", t.from), t.grid.clone())),
            )
            .collect();
        let targets = passages::targets_with(
            &elevation.door_exits,
            &links,
            &elevation.arrivals,
            &provisional,
        );
        let mut walkable = std::mem::take(&mut elevation.walkable);
        let slopes = {
            let protected = passages::protected(&elevation.options, &elevation.placements, |p| {
                effective_blocking(p.role, p.blocking)
            });
            let cover = &elevation.cover;
            crate::slopes::open(
                frame,
                elevation.input.sampler,
                cells,
                &elevation.options,
                &elevation.verdicts,
                |h| !protected[h as usize] && !crate::islands::on_border(h) && !cover.stands_on(h),
                &mut walkable,
                sides.as_mut().map(|sides| (sides, e)),
            )
        };
        let raised = {
            let elevation = &*elevation;
            let protected = passages::protected(&elevation.options, &elevation.placements, |p| {
                effective_blocking(p.role, p.blocking)
            });
            crate::raised::open(
                frame,
                elevation.input.sampler,
                cells,
                &elevation.options,
                &elevation.verdicts,
                |h| {
                    !protected[h as usize]
                        && !elevation.engine_blocked[h as usize]
                        && !elevation.input.blocked_hexes.contains(&h)
                        && !crate::islands::on_border(h)
                        && !elevation.cover.stands_on(h)
                },
                &provisional,
                &mut walkable,
                sides.as_mut().map(|sides| (sides, e)),
            )
        };
        let (passages, islands_left) = {
            let elevation = &*elevation;
            passages::reconnect(
                &mut walkable,
                &targets,
                || {
                    passages::open_costs(
                        frame,
                        elevation.input.sampler,
                        cells,
                        &elevation.options,
                        &walkable_before(&elevation.verdicts),
                        &elevation.placements,
                        |p| effective_blocking(p.role, p.blocking),
                        &elevation.cover,
                    )
                },
                |allow_outside_view| {
                    passages::relaxed_open_costs(
                        frame,
                        elevation.input.sampler,
                        cells,
                        &elevation.options,
                        &walkable_before(&elevation.verdicts),
                        &elevation.placements,
                        |p| effective_blocking(p.role, p.blocking),
                        allow_outside_view,
                    )
                },
                &elevation.options,
                elevation.options.reconnect,
                hub,
                sides.as_mut().map(|sides| (sides, e)),
            )
        };
        elevation.walkable = walkable;
        let passages: Vec<_> = slopes.into_iter().chain(raised).chain(passages).collect();
        elevation.opened = passages
            .iter()
            .flat_map(|p| p.opened.iter().copied())
            .collect();
        if elevation.options.bridge_link_islands && !elevation.opened.is_empty() {
            for &hex in &elevation.opened {
                if let Some(slot) = elevation.engine_blocked.get_mut(hex as usize) {
                    *slot = false;
                }
            }
            let opened = &elevation.opened;
            if elevation
                .placements
                .iter()
                .any(|p| p.role == Role::Scenery && p.blocking && opened.contains(&p.hex))
            {
                for p in elevation.placements.to_mut().iter_mut() {
                    if p.role == Role::Scenery && opened.contains(&p.hex) {
                        p.blocking = false;
                    }
                }
            }
        }
        elevation.passages = passages;
        for island in &islands_left {
            if island.reason == passages::ROUND {
                plan.notes.push(format!(
                    "no passage on elevation {e} round what closes a way, to the ground of {}",
                    island.holds.join(", ")
                ));
            }
        }
        elevation.islands_left = islands_left;
        elevation.border = walk::sealing_border(
            &elevation.walkable,
            &elevation.engine_blocked,
            &elevation.open,
        );
    }
    // The entrance (crate notes).
    let e = plan.entrance_elevation;
    let target = plan
        .entrance_near
        .map(|(p, _)| p)
        .or(target)
        .unwrap_or(plan.window_centre);
    let centre = plan.frame.tile_of_source(target[0], target[1]);
    let find = |e: usize| -> Option<(EntranceReport, Option<String>)> {
        let elevation = &plan.elevations[e];
        let grids = elevation.grid_hexes();
        let mut avoid = grids.clone();
        avoid.extend(elevation.arrival_hexes());
        let initial = entrance(
            &plan.frame,
            &elevation.walkable,
            centre,
            &grids,
            &avoid,
            &elevation.cover,
            elevation.options.entrance_box,
            elevation.options.entrance_sight,
            plan.exterior_entrance.is_some() && !elevation.options.entrance_in_main,
        )?;
        let exit_groups = door_exit_groups(
            &elevation.door_exits,
            &elevation.links,
            &elevation.town_exits,
        );
        let teleport_doors: BTreeSet<i32> = elevation.doors.iter().map(|d| d.door_hex).collect();
        let inner_doors: BTreeSet<i32> = elevation
            .door_hexes
            .iter()
            .copied()
            .filter(|h| !teleport_doors.contains(h))
            .collect();
        // Only on a whole-world layer's exterior (the maps with a world-map
        // exit, `MapPlan::whole_world_exterior`): a hub map's, an interior's
        // or a single map's arrival stays where it was, even with an
        // entrance target.
        let redirected = if plan.whole_world_exterior() {
            entrance_in_exit_component(
                &plan.frame,
                &elevation.walkable,
                centre,
                &grids,
                &avoid,
                &elevation.cover,
                elevation.options.entrance_box,
                elevation.options.entrance_sight,
                &initial,
                e,
                &exit_groups,
                &inner_doors,
            )
        } else {
            None
        };
        match redirected {
            Some((moved, note)) => Some((moved, Some(note))),
            None => Some((initial, None)),
        }
    };
    // The entrance elevation's own entrance when it lies inside the
    // engine's view border (every map that loaded before keeps it); else
    // the first other elevation, the most walkable first, whose entrance
    // does (a stair landing too small to hold anything but its door's
    // grids, or a floor wholly outside the border, would leave the map
    // unloadable); else the entrance elevation's, else any elevation's.
    let mut others: Vec<usize> = (0..plan.elevations.len()).filter(|o| *o != e).collect();
    others.sort_by_key(|o| {
        (
            std::cmp::Reverse(plan.elevations[*o].walkable.iter().filter(|w| **w).count()),
            *o,
        )
    });
    let own = find(e);
    let chosen = match own {
        Some((found, note)) if inside_view_border(found.hex) => Some((e, (found, note))),
        _ => others
            .iter()
            .find_map(|o| {
                find(*o)
                    .filter(|(f, _)| inside_view_border(f.hex))
                    .map(|f| (*o, f))
            })
            .or_else(|| own.map(|f| (e, f)))
            .or_else(|| others.iter().find_map(|o| find(*o).map(|f| (*o, f)))),
    };
    let (e, (entrance, moved_note)) = chosen.ok_or(BuildError::NoWalkableHex)?;
    if e != plan.entrance_elevation {
        plan.notes.push(format!(
            "entrance moved from elevation {} to elevation {e}: the first holds no walkable hex \
             inside the engine's view border off its exit grids",
            plan.entrance_elevation
        ));
        plan.entrance_elevation = e;
    }
    let arrival = entrance.hex;
    plan.elevations[e].entrance = Some(entrance);
    if moved_note.is_none() && plan.whole_world_exterior() {
        // `links::world_exit` (phase B) runs before the arrival is chosen,
        // so it can only keep the exit off the arrival's ring once that
        // arrival is known. A world-map exit on the arrival's ring is left
        // by the first step off the arrival in its direction: place it
        // again beside the arrival, off its ring.
        let ring: BTreeSet<i32> = std::iter::once(arrival)
            .chain(walk::neighbours(arrival))
            .collect();
        let touches = plan.elevations[e]
            .town_exits
            .iter()
            .any(|t| t.world && t.grid.iter().any(|h| ring.contains(h)));
        if touches {
            let note = match crate::links::follow_world_exit(plan, e) {
                Ok(Some(grid)) => format!(
                    "world-map exit moved off the arrival's ring on elevation {e} (hex \
                     {arrival}): to hexes {}",
                    grid.iter()
                        .map(i32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Ok(None) => String::new(),
                Err(why) => format!(
                    "world-map exit left on the arrival's ring on elevation {e} (hex \
                     {arrival}): {why}"
                ),
            };
            if !note.is_empty() {
                plan.notes.push(note);
            }
        }
    }
    if let Some(mut note) = moved_note {
        // The world-map exit was put beside the old arrival
        // (`links::world_exit`, phase B): it follows the arrival to its new
        // component.
        match crate::links::follow_world_exit(plan, e) {
            Ok(Some(grid)) => note.push_str(&format!(
                "; the world-map exit follows it to hexes {}",
                grid.iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Ok(None) => {}
            Err(why) => note.push_str(&format!("; the world-map exit stays where it was: {why}")),
        }
        plan.notes.push(note);
    }
    Ok(())
}

/// The exit grids that tell which ground reaches a way out of the map
/// (`entrance_in_exit_component`): stub exits, links and town-map exits,
/// without the world-map exit, which `links::world_exit` puts beside the
/// arrival whatever ground it stands on.
fn door_exit_groups<'g>(
    door_exits: &'g [DoorExit],
    links: &'g [PlannedLink],
    town_exits: &'g [PlannedTown],
) -> Vec<&'g [i32]> {
    door_exits
        .iter()
        .map(|x| x.grid_hexes.as_slice())
        .chain(links.iter().map(|l| l.grid.as_slice()))
        .chain(
            town_exits
                .iter()
                .filter(|t| !t.world)
                .map(|t| t.grid.as_slice()),
        )
        .filter(|g| !g.is_empty())
        .collect()
}

/// Phase C, second half: every critter on its elevation, clear of exits,
/// doors, the entrance, return and arrival hexes and passages (critter art
/// blocks movement).
pub(crate) fn place_critters(plan: &mut MapPlan) {
    if plan.input.critters.is_empty() {
        return;
    }
    for e in 0..plan.elevations.len() {
        let floor_needed = elevation_needed_hexes(plan, e);
        let elevation = &plan.elevations[e];
        let reserved = critter_reserved(plan, e);
        let empty = BTreeSet::new();
        let radius = |index: usize| {
            if plan.critter_elevation[index] != e || plan.input.critters[index].hidden {
                Err(OTHER_ELEVATION.to_owned())
            } else {
                plan.critter_radius[index].clone()
            }
        };
        let (spots, skipped, cut_counts, cut_notes) = critters::place_with_occupied(
            &plan.frame,
            plan.input.critters,
            &elevation.walkable,
            &elevation.walkable,
            &reserved,
            &empty,
            &floor_needed,
            radius,
            plan.input.options.place_every_critter,
            &arrival_markers(plan, e),
        );
        let skipped = skipped
            .into_iter()
            .filter(|s| {
                plan.critter_elevation[s.index] == e
                    && !plan.input.critters[s.index].hidden
                    && !plan.critter_foreign[s.index]
            })
            .collect();
        plan.elevations[e].spots = spots;
        plan.elevations[e].skipped_critters = skipped;
        plan.elevations[e].places_off_cuts.add(cut_counts);
        for note in cut_notes {
            plan.notes.push(format!("elevation {e}: {note}"));
        }
    }
}

/// The hexes no critter of elevation `e` may take: exit grids, doors, the
/// entrance, arrivals, passages and the keep-clear set of links.
pub(crate) fn critter_reserved(plan: &MapPlan, e: usize) -> BTreeSet<i32> {
    let elevation = &plan.elevations[e];
    let mut reserved = elevation.grid_hexes();
    if e == plan.entrance_elevation {
        reserved.extend(plan.entrance_hex());
    }
    reserved.extend(elevation.arrival_hexes());
    reserved.extend(&elevation.door_hexes);
    reserved.extend(&elevation.opened);
    reserved.extend(&elevation.ways);
    reserved.extend(crate::clearance::elevation_keep_clear(elevation));
    if e == 0 {
        for border in &plan.input.options.seamless_borders {
            reserved.extend(border.side.strip_hexes());
        }
    }
    reserved
}

/// Where the critters of elevation `e` would stand on its walkable grid as
/// it is now ([`place_critters`]'s rule, nothing recorded): what closing
/// the unreached asks before it closes anything.
pub(crate) fn would_place(plan: &MapPlan, e: usize) -> Vec<Spot> {
    if plan.input.critters.is_empty() {
        return Vec::new();
    }
    let reserved = critter_reserved(plan, e);
    place_on(plan, e, &plan.elevations[e].walkable, &reserved).0
}

/// The engine's view border (`vault-engine`, the map border of its view
/// centre): mirrored columns (`199 - column`) and rows, both exclusive. A
/// view centre, and so a map's entry hex, must lie inside it; the camera
/// never centres on a hex outside it. Every map is 200 by 200 hexes and
/// the border does not depend on its contents.
pub const VIEW_BORDER_COLUMNS: (i32, i32) = (43, 155);
pub const VIEW_BORDER_ROWS: (i32, i32) = (44, 155);

/// Steps from a door within which [`plan_map`] joins the walkable ground of
/// its two sides, and the most hexes one join adds.
const DOOR_JOIN_REACH: u32 = 5;
const DOOR_JOIN_MAX: usize = 6;

/// The hexes within `steps` steps of `hex` (itself included).
fn hexes_within(hex: i32, steps: u32) -> BTreeSet<i32> {
    let mut out = BTreeSet::from([hex]);
    let mut ring = vec![hex];
    for _ in 0..steps {
        let mut next = Vec::new();
        for h in ring {
            for n in walk::neighbours(h) {
                if out.insert(n) {
                    next.push(n);
                }
            }
        }
        ring = next;
    }
    out
}

/// Whether the camera can centre on `hex` ([`VIEW_BORDER_COLUMNS`],
/// [`VIEW_BORDER_ROWS`]).
pub fn inside_view_border(hex: i32) -> bool {
    if !(0..40_000).contains(&hex) {
        return false;
    }
    let (mirrored, row) = (199 - hex % 200, hex / 200);
    VIEW_BORDER_COLUMNS.0 < mirrored
        && mirrored < VIEW_BORDER_COLUMNS.1
        && VIEW_BORDER_ROWS.0 < row
        && row < VIEW_BORDER_ROWS.1
}

/// The entrance by the crate notes' rule: in the largest component (with
/// `nearest_component`, the component of the walkable hex nearest
/// `centre`), off the border and `avoid`, clearest [`Sight`] by `rule`
/// first, nearest `centre` within a tier; inside the engine's view border
/// before outside it, in another component (the largest first) before
/// outside it; else the walkable hex nearest `centre` off `grids`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn entrance(
    frame: &Frame,
    walkable: &[bool],
    centre: [f64; 2],
    grids: &BTreeSet<i32>,
    avoid: &BTreeSet<i32>,
    cover: &Cover,
    figure: [u32; 2],
    rule: crate::cover::SightRule,
    nearest_component: bool,
) -> Option<EntranceReport> {
    let nearest = walk::nearest_walkable(frame, walkable, centre, grids)?;
    let comps = islands::components(|h| walkable[h as usize]);
    let sought = if nearest_component {
        comps.of(nearest).unwrap_or(0)
    } else {
        0
    };
    let distance = |hex: i32| {
        frame.hex_centre_tile(hex).map_or(f64::INFINITY, |c| {
            (c[0] - centre[0]).powi(2) + (c[1] - centre[1]).powi(2)
        })
    };
    let mut candidates: Vec<(f64, i32)> = comps
        .members(sought)
        .filter(|hex| !islands::on_border(*hex) && !avoid.contains(hex))
        .map(|hex| (distance(hex), hex))
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let steps = |hex: i32| HexGrid::lattice_distance(nearest, hex).unwrap_or(0);
    // The sight tiers over one list of candidates: the first clear one,
    // else the first behind cover, else the first covered.
    let pick = |list: &mut dyn Iterator<Item = i32>, in_main: bool| -> Option<EntranceReport> {
        let mut fallback: [Option<i32>; 2] = [None, None];
        for hex in list {
            match cover.sight_by(hex, figure, rule) {
                Sight::Clear => {
                    return Some(EntranceReport {
                        hex,
                        sight: Sight::Clear,
                        in_main,
                        steps_from_centre: steps(hex),
                    });
                }
                Sight::Behind => {
                    fallback[0].get_or_insert(hex);
                }
                Sight::Covered => {
                    fallback[1].get_or_insert(hex);
                }
            }
        }
        [(fallback[0], Sight::Behind), (fallback[1], Sight::Covered)]
            .into_iter()
            .find_map(|(slot, sight)| {
                slot.map(|hex| EntranceReport {
                    hex,
                    sight,
                    in_main,
                    steps_from_centre: steps(hex),
                })
            })
    };
    // Inside the engine's view border first: an entry hex outside it fails
    // the map's load. Every entrance that loaded before is inside it, and
    // is then also the first of its tier among the hexes inside, so such a
    // map keeps its entrance; only one the border refused moves.
    if let Some(found) = pick(
        &mut candidates
            .iter()
            .map(|(_, hex)| *hex)
            .filter(|hex| inside_view_border(*hex)),
        true,
    ) {
        return Some(found);
    }
    // No hex of the sought component lies inside the border: the other
    // components' hexes inside it, the largest component first, each by
    // distance (a map that loads, its arrival joined to the rest by the
    // exits it holds).
    let sizes = comps.sizes();
    let mut others: Vec<(std::cmp::Reverse<usize>, f64, i32)> = (0..HEXES as i32)
        .filter(|hex| {
            walkable[*hex as usize]
                && inside_view_border(*hex)
                && !islands::on_border(*hex)
                && !avoid.contains(hex)
                && comps.of(*hex).is_some_and(|c| c != sought)
        })
        .map(|hex| {
            let size = comps.of(hex).map_or(0, |c| sizes[c]);
            (std::cmp::Reverse(size), distance(hex), hex)
        })
        .collect();
    others.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    if let Some(found) = pick(&mut others.iter().map(|(_, _, hex)| *hex), false) {
        return Some(found);
    }
    if let Some(found) = pick(&mut candidates.iter().map(|(_, hex)| *hex), true) {
        return Some(found);
    }
    Some(EntranceReport {
        hex: nearest,
        sight: cover.sight_by(nearest, figure, rule),
        in_main: comps.of(nearest) == Some(sought),
        steps_from_centre: 0,
    })
}

/// If `initial` sits on a walkable component whose inner-door-joined group
/// reaches zero link exits (`exit_groups`), redirects the entrance to the
/// qualifying in-view component (`>= FAR_DOORSTEP_GROUND` hexes, off border
/// and `avoid`) whose group reaches the most link exits (ties broken by
/// largest component size, nearest hex to `centre`, lower component id).
#[allow(clippy::too_many_arguments)]
fn entrance_in_exit_component(
    frame: &Frame,
    walkable: &[bool],
    centre: [f64; 2],
    grids: &BTreeSet<i32>,
    avoid: &BTreeSet<i32>,
    cover: &Cover,
    figure: [u32; 2],
    rule: crate::cover::SightRule,
    initial: &EntranceReport,
    elevation_idx: usize,
    exit_groups: &[&[i32]],
    inner_door_hexes: &BTreeSet<i32>,
) -> Option<(EntranceReport, String)> {
    if exit_groups.is_empty() {
        return None;
    }
    let comps = islands::components(|h| walkable[h as usize]);
    if comps.len() <= 1 {
        return None;
    }
    let init_c = comps.of(initial.hex)?;
    let mut parent: Vec<usize> = (0..comps.len()).collect();
    fn uf_find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let uf_union = |parent: &mut [usize], a: usize, b: usize| {
        let ra = uf_find(parent, a);
        let rb = uf_find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    };
    for &door_hex in inner_door_hexes {
        let mut first: Option<usize> = None;
        for n in walk::neighbours(door_hex) {
            if let Some(c) = comps.of(n) {
                match first {
                    None => first = Some(c),
                    Some(f) => uf_union(&mut parent, f, c),
                }
            }
        }
    }
    let mut group_exits = vec![0usize; comps.len()];
    for grid in exit_groups {
        let mut touched = BTreeSet::new();
        for &h in *grid {
            if let Some(c) = comps.of(h) {
                touched.insert(uf_find(&mut parent, c));
            }
        }
        for root in touched {
            group_exits[root] += 1;
        }
    }
    let init_root = uf_find(&mut parent, init_c);
    if group_exits[init_root] > 0 {
        return None;
    }
    let distance = |hex: i32| {
        frame.hex_centre_tile(hex).map_or(f64::INFINITY, |c| {
            (c[0] - centre[0]).powi(2) + (c[1] - centre[1]).powi(2)
        })
    };
    let sizes = comps.sizes();
    struct BestComponent {
        exits: usize,
        size: usize,
        min_dist: f64,
        id: usize,
        candidates: Vec<(f64, i32)>,
    }
    let mut best: Option<BestComponent> = None;
    for c in 0..comps.len() {
        if sizes[c] < crate::exits::FAR_DOORSTEP_GROUND {
            continue;
        }
        let exits = group_exits[uf_find(&mut parent, c)];
        if exits == 0 {
            continue;
        }
        let mut candidates: Vec<(f64, i32)> = comps
            .members(c)
            .filter(|hex| {
                inside_view_border(*hex) && !islands::on_border(*hex) && !avoid.contains(hex)
            })
            .map(|hex| (distance(hex), hex))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let min_d = candidates[0].0;
        let better = match &best {
            None => true,
            Some(prev) => {
                exits
                    .cmp(&prev.exits)
                    .then(sizes[c].cmp(&prev.size))
                    .then_with(|| prev.min_dist.total_cmp(&min_d))
                    .then(prev.id.cmp(&c))
                    == std::cmp::Ordering::Greater
            }
        };
        if better {
            best = Some(BestComponent {
                exits,
                size: sizes[c],
                min_dist: min_d,
                id: c,
                candidates,
            });
        }
    }
    let BestComponent {
        exits: best_exits,
        size: best_size,
        id: best_c,
        candidates,
        ..
    } = best?;
    let nearest = walk::nearest_walkable(frame, walkable, centre, grids).unwrap_or(initial.hex);
    let steps = |hex: i32| HexGrid::lattice_distance(nearest, hex).unwrap_or(0);
    let mut fallback: [Option<i32>; 2] = [None, None];
    let mut chosen: Option<EntranceReport> = None;
    for (_, hex) in candidates {
        match cover.sight_by(hex, figure, rule) {
            Sight::Clear => {
                chosen = Some(EntranceReport {
                    hex,
                    sight: Sight::Clear,
                    in_main: best_c == 0,
                    steps_from_centre: steps(hex),
                });
                break;
            }
            Sight::Behind => {
                fallback[0].get_or_insert(hex);
            }
            Sight::Covered => {
                fallback[1].get_or_insert(hex);
            }
        }
    }
    let report = chosen.or_else(|| {
        [(fallback[0], Sight::Behind), (fallback[1], Sight::Covered)]
            .into_iter()
            .find_map(|(slot, sight)| {
                slot.map(|hex| EntranceReport {
                    hex,
                    sight,
                    in_main: best_c == 0,
                    steps_from_centre: steps(hex),
                })
            })
    })?;
    let note = format!(
        "entrance component moved on elevation {elevation_idx}: component {init_c} ({} hexes, 0 \
         exits) -> component {best_c} ({best_size} hexes, {best_exits} exits) at hex {}",
        sizes[init_c], report.hex
    );
    Some((report, note))
}

/// Whether a placement is an interactive object of Target B's guarantee
/// (crate notes, "Target B"): a container or item, or scenery the caller
/// marks interactive ([`BuildOptions::interactive`]: terminals, scripted
/// activators). Doors are handled apart (their hexes are open already).
pub(crate) fn interactive_placement(placement: &Placement, interactive: &BTreeSet<String>) -> bool {
    match placement.role {
        Role::Container | Role::Item => true,
        Role::Scenery => interactive.contains(&placement.reference),
        Role::Door | Role::WallStrip | Role::FloorPiece => false,
    }
}

/// What [`open_approaches`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Approaches {
    /// Openable hexes made walkable, sorted.
    pub opened: BTreeSet<i32>,
    /// Targets still without a walkable neighbour in the main component.
    pub unreachable: Vec<(String, i32)>,
    /// Items to move for the reach across one hex: `(reference, from, to)`.
    pub moved: Vec<(String, i32, i32)>,
}

/// The longest way (in hexes) opened for one approach through wall hexes
/// whose ground walks, and through any wall hex on the grid.
pub(crate) const APPROACH_MAX: usize = 8;
pub(crate) const APPROACH_LOOSE_MAX: usize = 3;
/// The longest way opened through any ground on the grid nothing blocks
/// (the last pass).
pub(crate) const APPROACH_GROUND_MAX: usize = 3;

/// Target B, last (crate notes, "Target B"), on an interior elevation of a
/// layer that opens approaches ([`BuildOptions::open_object_approaches`],
/// no backdrop), once Phase C has joined the islands, closed what it
/// closes and stood every person. First, people never close a way: a
/// person standing where the walkable ground around them would fall
/// apart without their hex (a one-hex way), or who stands off the
/// walkable ground, moves to the nearest free hex that closes nothing
/// ([`people_off_pinches`]). Then each usable object
/// (a container, an item, a usable scenery object) without a walkable
/// neighbour in the elevation's main component, people's hexes counted as
/// taken, gets an approach ([`approaches_after_passages`]), and the
/// sealing border is laid again. Each move and opening is named in the
/// map's notes.
///
/// Under the open sky the plan sought its approaches toward the largest
/// ground there was, which may be ground nobody comes to (the city beyond a
/// plaza's barricades). There, painted or not, a usable object with no
/// neighbour on ground somebody arrives on ([`walked_ground`]), a door or a
/// hidden one too, gets its approach now, to the largest such ground; nobody
/// is moved.
pub(crate) fn last_approaches(plan: &mut MapPlan) {
    for e in 0..plan.elevations.len() {
        let elevation = &plan.elevations[e];
        let outdoors = elevation.options.interior.is_none();
        if !elevation.options.open_object_approaches
            || (elevation.input.backdrop.is_some() && !outdoors)
        {
            continue;
        }
        // People never close a way; a body closes none and stays.
        let dead = |s: &Spot| plan.input.critters[s.index].dead;
        let living: Vec<usize> = (0..elevation.spots.len())
            .filter(|i| !dead(&elevation.spots[*i]))
            .collect();
        let people: Vec<i32> = living.iter().map(|i| elevation.spots[*i].hex).collect();
        let mut reserved = critter_reserved(plan, e);
        reserved.extend(elevation.spots.iter().filter(|s| dead(s)).map(|s| s.hex));
        let moves: Vec<(usize, i32)> = people_off_pinches(
            &elevation.walkable,
            if outdoors { &[] } else { &people },
            &reserved,
            critters::CRITTER_RADIUS,
        )
        .into_iter()
        .map(|(i, to)| (living[i], to))
        .collect();
        if !moves.is_empty() {
            let lines: Vec<String> = moves
                .iter()
                .map(|(i, to)| {
                    let spot = &plan.elevations[e].spots[*i];
                    format!(
                        "{} (hex {} to {to})",
                        plan.input.critters[spot.index].reference, spot.hex
                    )
                })
                .collect();
            plan.notes.push(format!(
                "elevation {e}: {} people moved off a one-hex way or onto the ground: {}",
                moves.len(),
                lines.join(", ")
            ));
            for (i, to) in &moves {
                plan.elevations[e].spots[*i].hex = *to;
            }
        }
        let elevation = &plan.elevations[e];
        let interactive = &elevation.options.interactive;
        let taken: BTreeSet<i32> = elevation
            .spots
            .iter()
            .filter(|s| !plan.input.critters[s.index].dead)
            .map(|s| s.hex)
            .collect();
        // Under the open sky doors too (a locked one is opened by hand), and
        // what a script shows later.
        let hidden: &[Placement] = if outdoors {
            &elevation.hidden_placements
        } else {
            &[]
        };
        let used = |p: &&Placement| {
            interactive_placement(p, interactive) || (outdoors && p.role == Role::Door)
        };
        let mut targets: Vec<Target> = elevation
            .placements
            .iter()
            .chain(hidden)
            .filter(used)
            .map(|p| Target {
                reference: p.reference.clone(),
                hex: p.hex,
                facing: elevation.options.approach_facing.get(&p.reference).copied(),
                own: if p.role == Role::Container || p.role == Role::Scenery {
                    elevation
                        .footprints
                        .by_reference
                        .get(&p.reference)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    BTreeSet::new()
                },
                movable: false,
                walls: BTreeSet::new(),
            })
            .collect();
        targets.sort_by(|a, b| (a.hex, &a.reference).cmp(&(b.hex, &b.reference)));
        targets.dedup_by_key(|t| t.hex);
        if targets.is_empty() {
            continue;
        }
        let mut arrivals = elevation.arrival_hexes();
        arrivals.extend(plan.entrance_hex().filter(|_| e == plan.entrance_elevation));
        let target_hexes: BTreeSet<i32> = elevation
            .placements
            .iter()
            .filter(|p| p.role == Role::Door || interactive_placement(p, interactive))
            .map(|p| p.hex)
            .chain(taken.iter().copied())
            .collect();
        let elevation = &mut plan.elevations[e];
        let outcome = if outdoors {
            approaches_outdoors(
                &elevation.verdicts,
                &mut elevation.walkable,
                &elevation.engine_blocked,
                &taken,
                &target_hexes,
                &mut targets,
                &arrivals,
            )
        } else {
            approaches_after_passages(
                &elevation.verdicts,
                &mut elevation.walkable,
                &elevation.engine_blocked,
                &taken,
                &target_hexes,
                &targets,
            )
        };
        if outcome.opened.is_empty() {
            continue;
        }
        let opened = &outcome.opened;
        for &hex in opened {
            elevation.engine_blocked[hex as usize] = false;
            elevation.placement_blocks[hex as usize] = false;
        }
        if elevation
            .placements
            .iter()
            .any(|p| p.role == Role::Scenery && p.blocking && opened.contains(&p.hex))
        {
            for p in elevation.placements.to_mut().iter_mut() {
                if p.role == Role::Scenery && opened.contains(&p.hex) {
                    p.blocking = false;
                }
            }
        }
        elevation.wall_hexes.retain(|h| !opened.contains(h));
        elevation.opened_for_approach += opened.len();
        elevation.border = walk::sealing_border(
            &elevation.walkable,
            &elevation.engine_blocked,
            &elevation.open,
        );
        let served: Vec<String> = targets
            .iter()
            .filter(|t| !outcome.unreachable.iter().any(|(r, _)| *r == t.reference))
            .filter(|t| walk::neighbours(t.hex).any(|n| opened.contains(&n)))
            .map(|t| format!("{} (hex {})", t.reference, t.hex))
            .collect();
        let hexes: Vec<String> = opened.iter().map(ToString::to_string).collect();
        plan.notes.push(format!(
            "elevation {e}: last approaches: {} hexes opened ({}) for {}",
            opened.len(),
            hexes.join(", "),
            if served.is_empty() {
                "a way further out".to_owned()
            } else {
                served.join(", ")
            }
        ));
    }
}

/// The ground of `walkable` somebody comes to: the components that hold one of
/// `arrivals`.
fn walked_ground(walkable: &[bool], arrivals: &BTreeSet<i32>) -> Vec<bool> {
    let comps = crate::islands::components(|h| walkable[h as usize]);
    let entered: BTreeSet<usize> = arrivals.iter().filter_map(|h| comps.of(*h)).collect();
    (0..HEXES as i32)
        .map(|h| comps.of(h).is_some_and(|c| entered.contains(&c)))
        .collect()
}

/// People never close a way, and nobody stands off the ground
/// ([`last_approaches`]): of `people` (hexes, in order), each standing on
/// a pinch of the free ground (the walkable hexes no other person stands
/// on: a hex whose free neighbours fall in two or more components once it
/// is taken out), or off the walkable ground altogether (placed anyway
/// for want of room, [`BuildOptions::place_every_critter`]), moves to the
/// nearest walkable hex within `radius` steps (through walkable ground;
/// from off it, through any; ties to the lowest hex) that no person
/// stands on, `reserved` does not hold and that is no pinch itself; one
/// with no such hex stays. Taken one at a time, each move counted before
/// the next. Returns `(index in people, new hex)`.
pub(crate) fn people_off_pinches(
    walkable: &[bool],
    people: &[i32],
    reserved: &BTreeSet<i32>,
    radius: i32,
) -> Vec<(usize, i32)> {
    let mut at: Vec<i32> = people.to_vec();
    let walks = |h: i32| (0..HEXES as i32).contains(&h) && walkable[h as usize];
    // Whether `hex` is a pinch of the free ground with `others` taken.
    let pinch = |hex: i32, others: &BTreeSet<i32>| {
        let free = |h: i32| walks(h) && h != hex && !others.contains(&h);
        let starts: Vec<i32> = walk::neighbours(hex).filter(|n| free(*n)).collect();
        if starts.len() < 2 {
            return false;
        }
        // Flood from the first free neighbour; a pinch leaves another
        // free neighbour unreached.
        let mut seen = vec![false; HEXES];
        let mut queue = std::collections::VecDeque::from([starts[0]]);
        seen[starts[0] as usize] = true;
        while let Some(h) = queue.pop_front() {
            for n in walk::neighbours(h) {
                if free(n) && !seen[n as usize] {
                    seen[n as usize] = true;
                    queue.push_back(n);
                }
            }
        }
        starts.iter().any(|n| !seen[*n as usize])
    };
    let mut moves = Vec::new();
    for i in 0..at.len() {
        let hex = at[i];
        let others: BTreeSet<i32> = at
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, h)| *h)
            .collect();
        // Off the ground (placed anyway, `place_every_critter`), or on a
        // pinch of it.
        let off = !walks(hex);
        if !off && !pinch(hex, &others) {
            continue;
        }
        // Nearest first, through walkable ground (through any, from off it).
        let steps = |n: i32| (0..HEXES as i32).contains(&n) && (off || walks(n));
        let mut depth: BTreeMap<i32, i32> = BTreeMap::from([(hex, 0)]);
        let mut ring = vec![hex];
        let mut found = None;
        for d in 1..=radius {
            let mut next: Vec<i32> = ring
                .iter()
                .flat_map(|h| walk::neighbours(*h))
                .filter(|n| steps(*n) && !depth.contains_key(n))
                .collect();
            next.sort_unstable();
            next.dedup();
            for n in &next {
                depth.insert(*n, d);
            }
            found = next.iter().copied().find(|n| {
                walks(*n) && !others.contains(n) && !reserved.contains(n) && !pinch(*n, &others)
            });
            if found.is_some() || next.is_empty() {
                break;
            }
            ring = next;
        }
        if let Some(to) = found {
            at[i] = to;
            moves.push((i, to));
        }
    }
    moves
}

/// Target B's last pass ([`last_approaches`]): the plan sought each
/// object's approach toward the largest walkable component of its moment,
/// before Phase C's passages joined the islands and before the people
/// stood anywhere, so an object beside an island joined later (a landing
/// smaller than the rest until a newly walked flight grew the rest), or
/// behind people standing in a one-hex way, was left without one.
/// `targets` are tried again, as the plan tries them, against `walkable`
/// as Phase C left it, with the hexes in `taken` (where people stand)
/// counted as not walkable, since the engine's movement stops at a
/// person: first through ground nothing blocks, then through any ground
/// on the grid, at most [`APPROACH_GROUND_MAX`] hexes, never through the
/// hex of a door, a usable object or a person (`target_hexes`), never
/// through a hex the plan judged walkable but has since closed, and never
/// outside the view border. Opened hexes become walkable in `walkable`;
/// the outcome lists them and the targets still unreached.
pub(crate) fn approaches_after_passages(
    verdicts: &[Verdict],
    walkable: &mut [bool],
    engine_blocked: &[bool],
    taken: &BTreeSet<i32>,
    target_hexes: &BTreeSet<i32>,
    targets: &[Target],
) -> Approaches {
    let mut now: Vec<Verdict> = (0..HEXES)
        .map(
            |h| match (walkable.get(h).copied().unwrap_or(false), verdicts[h]) {
                // A person stands there: neither walked nor opened.
                _ if taken.contains(&(h as i32)) => Verdict::OffGrid,
                (true, _) => Verdict::Walkable,
                // Walked once, closed since (a pocket, a perch): left closed.
                (false, Verdict::Walkable) => Verdict::OffGrid,
                (false, v) => v,
            },
        )
        .collect();
    let ground = |h: usize| {
        inside_view_border(h as i32)
            && !target_hexes.contains(&(h as i32))
            && !matches!(now[h], Verdict::Walkable | Verdict::OffGrid)
    };
    let any_ground: Vec<bool> = (0..HEXES).map(ground).collect();
    let unblocked_ground: Vec<bool> = (0..HEXES)
        .map(|h| {
            any_ground[h]
                && now[h] != Verdict::Blocked
                && !engine_blocked.get(h).copied().unwrap_or(false)
        })
        .collect();
    let outcome = open_approaches(
        &mut now,
        &[
            (&unblocked_ground, APPROACH_GROUND_MAX),
            (&any_ground, APPROACH_GROUND_MAX),
        ],
        targets,
    );
    for &hex in &outcome.opened {
        walkable[hex as usize] = true;
    }
    outcome
}

/// [`approaches_after_passages`] under the open sky: only toward ground
/// somebody comes to from one of `arrivals` ([`walked_ground`]), and only for
/// the `targets` nobody can stand beside there (the others are taken out).
/// Nothing is opened beside ground nobody comes to: the way to a thing leads
/// nowhere else.
fn approaches_outdoors(
    verdicts: &[Verdict],
    walkable: &mut [bool],
    engine_blocked: &[bool],
    taken: &BTreeSet<i32>,
    target_hexes: &BTreeSet<i32>,
    targets: &mut Vec<Target>,
    arrivals: &BTreeSet<i32>,
) -> Approaches {
    let mut walked = walked_ground(walkable, arrivals);
    if !walked.contains(&true) {
        return Approaches::default();
    }
    targets.retain(|t| {
        !walked[t.hex as usize] && !walk::neighbours(t.hex).any(|n| walked[n as usize])
    });
    let beyond = |h: i32| walkable[h as usize] && !walked[h as usize];
    let verdicts: Vec<Verdict> = (0..HEXES as i32)
        .map(|h| {
            if walk::neighbours(h).any(beyond) {
                Verdict::OffGrid
            } else {
                verdicts[h as usize]
            }
        })
        .collect();
    let outcome = approaches_after_passages(
        &verdicts,
        &mut walked,
        engine_blocked,
        taken,
        target_hexes,
        targets,
    );
    for &hex in &outcome.opened {
        walkable[hex as usize] = true;
    }
    outcome
}

/// Components of walkable hexes (six-neighbour); `u32::MAX` where not
/// walkable. Returns the labels and each component's size.
fn components(verdicts: &[Verdict]) -> (Vec<u32>, Vec<usize>) {
    let mut label = vec![u32::MAX; HEXES];
    let mut sizes = Vec::new();
    for start in 0..HEXES {
        if verdicts[start] != Verdict::Walkable || label[start] != u32::MAX {
            continue;
        }
        let id = sizes.len() as u32;
        label[start] = id;
        let mut queue = std::collections::VecDeque::from([start as i32]);
        let mut size = 0;
        while let Some(h) = queue.pop_front() {
            size += 1;
            for n in walk::neighbours(h) {
                let n = n as usize;
                if verdicts[n] == Verdict::Walkable && label[n] == u32::MAX {
                    label[n] = id;
                    queue.push_back(n as i32);
                }
            }
        }
        sizes.push(size);
    }
    (label, sizes)
}

/// The pinch rule (`BuildOptions::open_pinch_objects`): of `candidates`
/// (the hexes of usable objects that block, sorted), those to open. A
/// candidate is opened when its hex walks once it is open (`walkable`:
/// the ground with every candidate's hex open) and its walkable
/// neighbours fall in two or more components of the free ground: the
/// walkable hexes that are no unopened candidate's and not `taken` (where
/// people stand). Opened one at a time, lowest hex first, each joining
/// its components before the next is tested, so a run of objects across
/// one aisle opens only as many as it takes.
pub(crate) fn pinch_objects(
    walkable: &[bool],
    candidates: &[i32],
    taken: &BTreeSet<i32>,
) -> BTreeSet<i32> {
    let candidate: BTreeSet<i32> = candidates.iter().copied().collect();
    let mut opened = BTreeSet::new();
    loop {
        let free = |h: i32| {
            walkable.get(h as usize).copied().unwrap_or(false)
                && !taken.contains(&h)
                && (!candidate.contains(&h) || opened.contains(&h))
        };
        let mut label = vec![u32::MAX; walkable.len()];
        let mut next = 0u32;
        for start in 0..walkable.len() as i32 {
            if label[start as usize] != u32::MAX || !free(start) {
                continue;
            }
            label[start as usize] = next;
            let mut queue = std::collections::VecDeque::from([start]);
            while let Some(h) = queue.pop_front() {
                for n in walk::neighbours(h) {
                    if label[n as usize] == u32::MAX && free(n) {
                        label[n as usize] = next;
                        queue.push_back(n);
                    }
                }
            }
            next += 1;
        }
        let pinch = candidates.iter().copied().find(|&c| {
            if opened.contains(&c)
                || taken.contains(&c)
                || !walkable.get(c as usize).copied().unwrap_or(false)
            {
                return false;
            }
            let sides: BTreeSet<u32> = walk::neighbours(c)
                .filter(|n| free(*n))
                .map(|n| label[n as usize])
                .collect();
            sides.len() >= 2
        });
        match pinch {
            Some(c) => {
                opened.insert(c);
            }
            None => return opened,
        }
    }
}

/// The largest walkable component (ties to the lowest label).
fn main_component(sizes: &[usize]) -> Option<u32> {
    sizes
        .iter()
        .enumerate()
        .max_by_key(|(i, s)| (**s, std::cmp::Reverse(*i)))
        .map(|(i, _)| i as u32)
}

/// The hex exactly two steps from `hex` that `in_main` accepts and that
/// is reached across a neighbour of `hex` not in `walls` (furniture, never
/// a painted wall), lowest first: where an item closed in by furniture is
/// moved for the reach across one hex (crate notes, "Target B").
pub(crate) fn reach_across(
    hex: i32,
    in_main: &impl Fn(i32) -> bool,
    walls: &BTreeSet<i32>,
) -> Option<i32> {
    let near: BTreeSet<i32> = walk::neighbours(hex).chain([hex]).collect();
    let mut ring: BTreeSet<i32> = BTreeSet::new();
    for n in walk::neighbours(hex).filter(|n| !walls.contains(n)) {
        ring.extend(walk::neighbours(n).filter(|m| !near.contains(m)));
    }
    ring.into_iter().find(|h| in_main(*h))
}

/// One target of [`open_approaches`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub reference: String,
    pub hex: i32,
    /// The hex direction (0 to 5) the object's front faces
    /// ([`crate::BuildOptions::approach_facing`]): a way is first sought
    /// through the neighbours on that side (that direction and the two
    /// beside it), then through any.
    pub facing: Option<u8>,
    /// Hexes of the object's own furniture footprint, which its own
    /// approach may open (a container closed in by its own body).
    pub own: BTreeSet<i32>,
    /// An item: when the first pass finds no way, it is moved to a walkable
    /// hex two steps away ([`reach_across`], [`Approaches::moved`]) before
    /// the later passes open anything, never across a hex of `walls`.
    pub movable: bool,
    /// The target's neighbours that are painted wall hexes.
    pub walls: BTreeSet<i32>,
}

impl Target {
    /// A target with no facing and no footprint of its own.
    #[cfg(test)]
    pub(crate) fn at(reference: &str, hex: i32) -> Self {
        Target {
            reference: reference.to_owned(),
            hex,
            facing: None,
            own: BTreeSet::new(),
            movable: false,
            walls: BTreeSet::new(),
        }
    }
}

/// Target B's approach rule: every target (an interactive object's hex)
/// needs a walkable neighbour in the largest walkable component. A target
/// without one gets the shortest way to that component opened through each
/// pass's `openable` hexes (and its own footprint, [`Target::own`]) in
/// turn, walking through walkable hexes of other components too, at most
/// the pass's length from the target; the opened hexes become walkable in
/// `verdicts`. With [`Target::facing`] every pass is first tried from the
/// front side only. Ties go to the lowest hex numbers, so the result does
/// not depend on the order of anything but the targets (handled in order).
pub(crate) fn open_approaches(
    verdicts: &mut [Verdict],
    passes: &[(&[bool], usize)],
    targets: &[Target],
) -> Approaches {
    let mut out = Approaches::default();
    let (mut label, mut sizes) = components(verdicts);
    let (first, rest) = passes.split_at(passes.len().min(1));
    for target in targets {
        let sides: &[Option<u8>] = match target.facing {
            Some(f) if f < 6 => &[Some(f), None][..],
            _ => &[None][..],
        };
        let mut attempt = |passes: &[(&[bool], usize)],
                           verdicts: &mut [Verdict],
                           label: &mut Vec<u32>,
                           sizes: &mut Vec<usize>| {
            for side in sides {
                for (openable, max) in passes {
                    if let Some(opened) =
                        open_one(verdicts, openable, *max, target, *side, label, sizes)
                    {
                        if !opened.is_empty() {
                            out.opened.extend(opened);
                            (*label, *sizes) = components(verdicts);
                        }
                        return true;
                    }
                }
            }
            false
        };
        if attempt(first, verdicts, &mut label, &mut sizes) {
            continue;
        }
        // An item is moved before anything more is opened for it.
        if target.movable {
            let main = main_component(&sizes);
            let in_main = |h: i32| main.is_some_and(|m| label[h as usize] == m);
            if let Some(to) = reach_across(target.hex, &in_main, &target.walls) {
                out.moved.push((target.reference.clone(), target.hex, to));
                continue;
            }
        }
        if attempt(rest, verdicts, &mut label, &mut sizes) {
            continue;
        }
        out.unreachable.push((target.reference.clone(), target.hex));
    }
    out
}

/// One target of [`open_approaches`] through one pass: `Some` with the
/// hexes opened (none when a neighbour reaches already), `None` when no
/// way of at most `max` hexes exists. With `side`, the way leaves the
/// target through a neighbour in that direction or one beside it.
fn open_one(
    verdicts: &mut [Verdict],
    openable: &[bool],
    max: usize,
    target: &Target,
    side: Option<u8>,
    label: &[u32],
    sizes: &[usize],
) -> Option<Vec<i32>> {
    let hex = target.hex;
    let main = main_component(sizes)?;
    let reached = |h: i32, label: &[u32]| label[h as usize] == main;
    if walk::neighbours(hex).any(|n| reached(n, label)) {
        return Some(Vec::new());
    }
    let opens = |h: i32| openable[h as usize] || target.own.contains(&h);
    // Breadth first from the target's neighbours.
    let mut parent: BTreeMap<i32, i32> = BTreeMap::new();
    let mut depth: BTreeMap<i32, usize> = BTreeMap::new();
    let mut queue = std::collections::VecDeque::new();
    let passable = |h: i32| opens(h) || verdicts[h as usize] == Verdict::Walkable;
    let front = |d: u8| side.is_none_or(|f| d == f || d == (f + 1) % 6 || d == (f + 5) % 6);
    let mut first: Vec<i32> = (0..6u8)
        .filter(|d| front(*d))
        .filter_map(|d| HexGrid::neighbor(hex, d).ok().flatten())
        .filter(|n| passable(*n))
        .collect();
    first.sort_unstable();
    for n in first {
        depth.insert(n, 1);
        parent.insert(n, hex);
        queue.push_back(n);
    }
    let mut goal = None;
    while let Some(h) = queue.pop_front() {
        if reached(h, label) {
            goal = Some(h);
            break;
        }
        let d = depth[&h];
        if d >= max {
            continue;
        }
        let mut next: Vec<i32> = walk::neighbours(h)
            .filter(|n| *n != hex && passable(*n) && !depth.contains_key(n))
            .collect();
        next.sort_unstable();
        for n in next {
            depth.insert(n, d + 1);
            parent.insert(n, h);
            queue.push_back(n);
        }
    }
    let mut h = goal?;
    let mut opened = Vec::new();
    while h != hex {
        if opens(h) && verdicts[h as usize] != Verdict::Walkable {
            verdicts[h as usize] = Verdict::Walkable;
            opened.push(h);
        }
        h = parent[&h];
    }
    Some(opened)
}

#[cfg(test)]
mod approach_tests {
    use super::*;

    fn line(verdicts: &mut [Verdict], from: i32, to: i32) {
        for h in from..=to {
            verdicts[h as usize] = Verdict::Walkable;
        }
    }

    #[test]
    fn outdoors_an_approach_leads_to_the_ground_somebody_arrives_on() {
        // A plaza with an arrival, an intercom two steps off its edge, and
        // beyond it a far larger ground nobody comes to.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..105 {
            line(&mut verdicts, row * 200 + 90, row * 200 + 99);
        }
        for row in 60..140 {
            line(&mut verdicts, row * 200 + 110, row * 200 + 150);
        }
        let plaza = 100 * 200 + 99;
        let intercom = plaza + 2;
        let walkable: Vec<bool> = verdicts.iter().map(|v| *v == Verdict::Walkable).collect();
        let none = vec![false; HEXES];
        let (nobody, hexes) = (BTreeSet::new(), BTreeSet::from([intercom]));
        let target = [Target::at("intercom", intercom)];
        // Toward the largest ground there is no way.
        let mut ground = walkable.clone();
        let out =
            approaches_after_passages(&verdicts, &mut ground, &none, &nobody, &hexes, &target);
        assert!(out.opened.is_empty() && out.unreachable.len() == 1);
        // Toward the plaza there is.
        let arrive = |arrivals: &[i32]| {
            let mut ground = walkable.clone();
            let mut targets = target.to_vec();
            targets.push(Target::at("beside the plaza", plaza + 1 - 200));
            let arrivals = arrivals.iter().copied().collect();
            let out = approaches_outdoors(
                &verdicts,
                &mut ground,
                &none,
                &nobody,
                &hexes,
                &mut targets,
                &arrivals,
            );
            (out, ground, targets.len())
        };
        let (out, ground, left) = arrive(&[100 * 200 + 92]);
        assert_eq!((out.opened.len(), left), (1, 1));
        let step = *out.opened.first().unwrap();
        assert!(ground[step as usize] && walk::neighbours(step).any(|n| n == intercom));
        assert!(walk::neighbours(step).any(|n| walkable[n as usize]));
        // Where nobody arrives nothing is opened.
        assert!(arrive(&[]).0.opened.is_empty());
        // Nor where the step would lead on to ground nobody comes to.
        for row in 97..104 {
            line(&mut verdicts, row * 200 + 102, row * 200 + 109);
        }
        let walkable: Vec<bool> = verdicts.iter().map(|v| *v == Verdict::Walkable).collect();
        let mut ground = walkable.clone();
        let out = approaches_outdoors(
            &verdicts,
            &mut ground,
            &none,
            &nobody,
            &hexes,
            &mut target.to_vec(),
            &BTreeSet::from([100 * 200 + 92]),
        );
        let joined = crate::islands::components(|h| ground[h as usize]);
        assert_ne!(joined.of(plaza), joined.of(100 * 200 + 120), "{out:?}");
    }

    #[test]
    fn an_object_beside_an_island_the_passages_joined_gets_its_approach_then() {
        // A big block, and a small island (a landing) with a terminal one
        // hex off its side: the hex between walks nowhere yet.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..105 {
            line(&mut verdicts, row * 200 + 117, row * 200 + 140);
        }
        for row in 99..102 {
            line(&mut verdicts, row * 200 + 100, row * 200 + 105);
        }
        let target = 100 * 200 + 98;
        assert!(inside_view_border(target));
        assert!(!walk::neighbours(target).any(|n| verdicts[n as usize] == Verdict::Walkable));
        // When the plan seeks approaches, the island is not the main
        // component and the block is too far: no approach.
        let ground: Vec<bool> = (0..HEXES as i32)
            .map(|h| {
                inside_view_border(h) && h != target && verdicts[h as usize] != Verdict::Walkable
            })
            .collect();
        let mut planned = verdicts.clone();
        let out = open_approaches(
            &mut planned,
            &[(&ground, APPROACH_GROUND_MAX)],
            &[Target::at("terminal", target)],
        );
        assert_eq!(out.unreachable, vec![("terminal".to_owned(), target)]);
        // Phase C's passage joins the island to the block.
        let mut walkable: Vec<bool> = planned.iter().map(|v| *v == Verdict::Walkable).collect();
        for column in 106..117 {
            walkable[(100 * 200 + column) as usize] = true;
        }
        let targets = BTreeSet::from([target]);
        let mut joined = walkable.clone();
        let out = approaches_after_passages(
            &planned,
            &mut joined,
            &vec![false; HEXES],
            &BTreeSet::new(),
            &targets,
            &[Target::at("terminal", target)],
        );
        assert!(out.unreachable.is_empty(), "{out:?}");
        assert_eq!(out.opened.len(), 1, "{out:?}");
        let hex = *out.opened.first().unwrap();
        assert!(joined[hex as usize] && walk::neighbours(target).any(|n| n == hex));
        // Only that hex changed.
        let changed: Vec<usize> = (0..HEXES).filter(|h| joined[*h] != walkable[*h]).collect();
        assert_eq!(changed, vec![hex as usize]);
        // A hex the plan walked but has closed since stays closed: with
        // every neighbour of the terminal so, it stays unreached.
        let mut closed_verdicts = planned.clone();
        for n in walk::neighbours(target) {
            closed_verdicts[n as usize] = Verdict::Walkable;
        }
        let mut closed = walkable.clone();
        let out = approaches_after_passages(
            &closed_verdicts,
            &mut closed,
            &vec![false; HEXES],
            &BTreeSet::new(),
            &targets,
            &[Target::at("terminal", target)],
        );
        assert!(
            out.opened.is_empty() && out.unreachable.len() == 1,
            "{out:?}"
        );
        assert_eq!(closed, walkable);
    }

    #[test]
    fn a_person_in_a_one_hex_way_moves_off_it() {
        // A big block and a pocket joined by a one-hex corridor in which a
        // person stands; a chest in the pocket, another person in the
        // block.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..105 {
            line(&mut verdicts, row * 200 + 117, row * 200 + 140);
        }
        for row in 99..102 {
            line(&mut verdicts, row * 200 + 104, row * 200 + 108);
        }
        line(&mut verdicts, 100 * 200 + 109, 100 * 200 + 116);
        let walkable: Vec<bool> = verdicts.iter().map(|v| *v == Verdict::Walkable).collect();
        let in_corridor = 100 * 200 + 112;
        let in_block = 97 * 200 + 130;
        let reserved = BTreeSet::from([100 * 200 + 111]);
        let moves = people_off_pinches(
            &walkable,
            &[in_block, in_corridor],
            &reserved,
            critters::CRITTER_RADIUS,
        );
        // Only the one in the corridor moves, off the corridor, not onto a
        // reserved hex.
        assert_eq!(moves.len(), 1, "{moves:?}");
        let (who, to) = moves[0];
        assert_eq!(who, 1);
        assert!(walkable[to as usize] && !reserved.contains(&to));
        assert!(!(100 * 200 + 109..=100 * 200 + 116).contains(&to), "{to}");
        // With the people where they now stand, the chest's pocket joins
        // the block.
        let chest = 100 * 200 + 104;
        let engine: Vec<Verdict> = (0..HEXES)
            .map(|h| {
                if walkable[h] && h as i32 != to && h as i32 != in_block {
                    Verdict::Walkable
                } else {
                    Verdict::OffNavmesh
                }
            })
            .collect();
        let (label, sizes) = components(&engine);
        let main = main_component(&sizes).unwrap();
        assert!(walk::neighbours(chest).any(|n| label[n as usize] == main));
        // The last pass's approaches open nothing for it then.
        let mut joined = walkable.clone();
        let out = approaches_after_passages(
            &verdicts,
            &mut joined,
            &vec![false; HEXES],
            &BTreeSet::from([to, in_block]),
            &BTreeSet::from([chest]),
            &[Target::at("chest", chest)],
        );
        assert!(
            out.opened.is_empty() && out.unreachable.is_empty(),
            "{out:?}"
        );
        // One placed off the ground, two hexes from the block, steps onto it.
        let off = 97 * 200 + 115;
        assert!(!walkable[off as usize]);
        let moves = people_off_pinches(&walkable, &[off], &reserved, critters::CRITTER_RADIUS);
        assert_eq!(moves.len(), 1, "{moves:?}");
        assert!(walkable[moves[0].1 as usize]);
        // Nobody on a pinch or off the ground: nobody moves.
        assert!(
            people_off_pinches(&walkable, &[in_block], &reserved, critters::CRITTER_RADIUS)
                .is_empty()
        );
    }

    #[test]
    fn a_sealed_object_gets_the_shortest_way_through_wall_hexes() {
        // A big walkable block, and a container at 20_110 with six columns
        // of openable wall hexes between it and the block.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..105 {
            line(&mut verdicts, row * 200 + 117, row * 200 + 140);
        }
        let mut openable = vec![false; HEXES];
        for row in 99..102 {
            for column in 111..117 {
                openable[row * 200 + column] = true;
            }
        }
        let target = 100 * 200 + 110;
        let out = open_approaches(
            &mut verdicts,
            &[(&openable, APPROACH_MAX)],
            &[Target::at("box", target)],
        );
        assert!(out.unreachable.is_empty(), "{out:?}");
        assert!(!out.opened.is_empty() && out.opened.len() <= 6, "{out:?}");
        // Now a neighbour is walkable and joined to the block.
        let (label, sizes) = components(&verdicts);
        let main = sizes.iter().enumerate().max_by_key(|(_, s)| **s).unwrap().0 as u32;
        assert!(walk::neighbours(target).any(|n| label[n as usize] == main));
        // Only openable hexes were opened.
        assert!(out.opened.iter().all(|h| openable[*h as usize]));
    }

    #[test]
    fn a_facing_opens_the_way_on_the_object_s_front_side() {
        // One walkable area shaped like a U: a block west and a block east
        // of the target, joined far to the north. Openable wall hexes in the
        // target's row: two to the west, three to the east.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..=105 {
            line(&mut verdicts, row * 200 + 100, row * 200 + 107);
            line(&mut verdicts, row * 200 + 114, row * 200 + 121);
        }
        for row in 85..=94 {
            line(&mut verdicts, row * 200 + 100, row * 200 + 121);
        }
        let mut openable = vec![false; HEXES];
        for column in [108, 109, 111, 112, 113] {
            openable[100 * 200 + column] = true;
        }
        let target = 100 * 200 + 110;
        let column = |h: &i32| h % 200;
        // Without a facing: the shortest way, west.
        let mut plain = verdicts.clone();
        let out = open_approaches(
            &mut plain,
            &[(&openable, APPROACH_MAX)],
            &[Target::at("box", target)],
        );
        assert!(out.unreachable.is_empty());
        assert!(out.opened.iter().all(|h| column(h) < 110), "{out:?}");
        // Facing east (direction 4 at an even column): the front side.
        let mut faced = verdicts.clone();
        let out = open_approaches(
            &mut faced,
            &[(&openable, APPROACH_MAX)],
            &[Target {
                facing: Some(4),
                ..Target::at("box", target)
            }],
        );
        assert!(out.unreachable.is_empty());
        assert_eq!(out.opened.len(), 3, "{out:?}");
        assert!(out.opened.iter().all(|h| column(h) > 110), "{out:?}");
        // A front with no way at all falls back to any side.
        let mut closed = openable.clone();
        for column in [111, 112, 113] {
            closed[100 * 200 + column] = false;
        }
        let out = open_approaches(
            &mut verdicts,
            &[(&closed, APPROACH_MAX)],
            &[Target {
                facing: Some(4),
                ..Target::at("box", target)
            }],
        );
        assert!(out.unreachable.is_empty());
        assert!(out.opened.iter().all(|h| column(h) < 110), "{out:?}");
    }

    #[test]
    fn an_item_with_no_way_is_moved_before_the_later_passes_open_anything() {
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for row in 95..105 {
            line(&mut verdicts, row * 200 + 100, row * 200 + 140);
        }
        // The item's six neighbours are not walkable and only the second
        // pass could open them.
        let target = 100 * 200 + 120;
        let mut late = vec![false; HEXES];
        for n in walk::neighbours(target) {
            verdicts[n as usize] = Verdict::Blocked;
            late[n as usize] = true;
        }
        let none = vec![false; HEXES];
        let item = Target {
            movable: true,
            ..Target::at("can", target)
        };
        let out = open_approaches(
            &mut verdicts.clone(),
            &[(&none, APPROACH_MAX), (&late, APPROACH_LOOSE_MAX)],
            std::slice::from_ref(&item),
        );
        assert!(
            out.opened.is_empty() && out.unreachable.is_empty(),
            "{out:?}"
        );
        assert_eq!(out.moved.len(), 1);
        let (_, from, to) = out.moved[0].clone();
        assert_eq!(from, target);
        assert!(!walk::neighbours(target).any(|n| n == to));
        assert!(walk::neighbours(target).any(|n| walk::neighbours(n).any(|m| m == to)));
        assert_eq!(verdicts[to as usize], Verdict::Walkable);
        // Never across a painted wall: with every neighbour a wall hex the
        // item stays and the second pass opens one.
        let walled = Target {
            walls: walk::neighbours(target).collect(),
            ..item.clone()
        };
        let out = open_approaches(
            &mut verdicts.clone(),
            &[(&none, APPROACH_MAX), (&late, APPROACH_LOOSE_MAX)],
            std::slice::from_ref(&walled),
        );
        assert!(
            out.moved.is_empty() && out.unreachable.is_empty(),
            "{out:?}"
        );
        assert_eq!(out.opened.len(), 1);
        // Not an item: the second pass opens a neighbour instead.
        let out = open_approaches(
            &mut verdicts,
            &[(&none, APPROACH_MAX), (&late, APPROACH_LOOSE_MAX)],
            &[Target::at("box", target)],
        );
        assert!(out.moved.is_empty() && out.unreachable.is_empty());
        assert_eq!(out.opened.len(), 1);
    }

    #[test]
    fn a_reachable_object_opens_nothing_and_an_isolated_one_is_listed() {
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        line(&mut verdicts, 20_000 + 100, 20_000 + 150);
        let openable = vec![false; HEXES];
        let near = 20_200 + 120;
        let far = 30_000 + 50;
        let out = open_approaches(
            &mut verdicts,
            &[(&openable, APPROACH_MAX)],
            &[Target::at("near", near), Target::at("far", far)],
        );
        assert!(out.opened.is_empty());
        assert_eq!(out.unreachable, vec![("far".to_owned(), far)]);
    }
}

#[cfg(test)]
mod entrance_tests {
    use super::*;

    fn frame() -> Frame {
        let projection = foundry_render::Projection::new(&foundry_render::Calibration::default())
            .expect("projection");
        let window = mir::MapWindow::from_center([1300.0, 1300.0], projection.tile_units());
        Frame::new(&window, &projection).expect("frame")
    }

    #[test]
    fn an_entrance_falls_inside_the_view_border_even_off_the_largest_component() {
        let frame = frame();
        // The largest component: rows 2 to 30, all outside the border; a
        // small one in the middle of the map.
        let mut walkable = vec![false; HEXES];
        for row in 2..30 {
            for column in 2..198 {
                walkable[row * 200 + column] = true;
            }
        }
        let middle = 100 * 200 + 100;
        for h in crate::exits::hexes_around(middle, 2, false) {
            walkable[h as usize] = true;
        }
        let cover = Cover::new(&[], &[]);
        let centre = frame.hex_centre_tile(10 * 200 + 100).expect("centre");
        let found = entrance(
            &frame,
            &walkable,
            centre,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            false,
        )
        .expect("an entrance");
        assert!(inside_view_border(found.hex), "{found:?}");
        assert!(!found.in_main, "{found:?}");
        // With the largest component inside the border, it is chosen there
        // as before.
        for row in 50..150 {
            for column in 50..150 {
                walkable[row * 200 + column] = true;
            }
        }
        let centre = frame.hex_centre_tile(70 * 200 + 100).expect("centre");
        let found = entrance(
            &frame,
            &walkable,
            centre,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            false,
        )
        .expect("an entrance");
        assert!(inside_view_border(found.hex) && found.in_main, "{found:?}");
    }

    #[test]
    fn entrance_redirects_from_doorless_component_to_component_with_most_exits() {
        let frame = frame();
        let mut walkable = vec![false; HEXES];
        // Large outer component (rows 60..85, cols 60..80 -> 500 hexes): 0 exits.
        for row in 60..85 {
            for col in 60..80 {
                walkable[row * 200 + col] = true;
            }
        }
        // Medium courtyard (rows 95..105, cols 95..105 -> 100 hexes): 2 exits.
        for row in 95..105 {
            for col in 95..105 {
                walkable[row * 200 + col] = true;
            }
        }
        // Larger side courtyard (rows 115..125, cols 90..110 -> 200 hexes): 1 exit.
        for row in 115..125 {
            for col in 90..110 {
                walkable[row * 200 + col] = true;
            }
        }
        // Tiny pocket (rows 95..97, cols 130..132 -> 4 hexes < FAR_DOORSTEP_GROUND): 3 exits.
        for row in 95..97 {
            for col in 130..132 {
                walkable[row * 200 + col] = true;
            }
        }
        let exit_a = [96 * 200 + 96];
        let exit_b = [103 * 200 + 103];
        let exit_c = [120 * 200 + 100];
        let pocket_1 = [95 * 200 + 130];
        let pocket_2 = [95 * 200 + 131];
        let pocket_3 = [96 * 200 + 130];
        let exit_groups: Vec<&[i32]> =
            vec![&exit_a, &exit_b, &exit_c, &pocket_1, &pocket_2, &pocket_3];
        let grids: BTreeSet<i32> = exit_groups.iter().flat_map(|g| g.iter().copied()).collect();
        let cover = Cover::new(&[], &[]);
        let centre = frame.hex_centre_tile(72 * 200 + 70).expect("centre");
        let initial = entrance(
            &frame,
            &walkable,
            centre,
            &grids,
            &grids,
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            true,
        )
        .expect("initial entrance");
        // Initial lands in the 500-hex doorless component.
        assert_eq!(initial.hex / 200, 72);

        let (moved, note) = entrance_in_exit_component(
            &frame,
            &walkable,
            centre,
            &grids,
            &grids,
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            &initial,
            0,
            &exit_groups,
            &BTreeSet::new(),
        )
        .expect("must redirect off doorless component");
        let row = moved.hex / 200;
        let col = moved.hex % 200;
        assert!(
            (95..105).contains(&row) && (95..105).contains(&col),
            "must choose the 2-exit courtyard over the 1-exit larger courtyard and 4-hex pocket: {moved:?} ({note})"
        );
        assert!(
            note.contains("entrance component moved on elevation 0") && note.contains("2 exits"),
            "{note}"
        );

        // Joining the outer component to the 1-exit courtyard via an openable inner door
        // keeps the original entrance put.
        walkable[85 * 200 + 70] = true;
        // Bridge row 86..114 is non-walkable except a single inner door at (85, 70)'s side:
        // test directly with a 1-hex-separated adjacent room joined by an inner door hex.
        let mut door_walkable = vec![false; HEXES];
        for row in 70..80 {
            for col in 70..80 {
                door_walkable[row * 200 + col] = true;
            }
        }
        // Leave row 80 blocked except an inner door at (80, 75) separating rows 70..80 and 81..91.
        for row in 81..91 {
            for col in 70..80 {
                door_walkable[row * 200 + col] = true;
            }
        }
        let inner_door = 80 * 200 + 75;
        let room_exit = [85 * 200 + 75];
        let room_grids = BTreeSet::from([room_exit[0]]);
        let room_centre = frame.hex_centre_tile(75 * 200 + 75).expect("room centre");
        let room_init = entrance(
            &frame,
            &door_walkable,
            room_centre,
            &room_grids,
            &room_grids,
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            true,
        )
        .expect("room initial");
        assert!(
            entrance_in_exit_component(
                &frame,
                &door_walkable,
                room_centre,
                &room_grids,
                &room_grids,
                &cover,
                [1, 1],
                crate::cover::SightRule::AnyPixel,
                &room_init,
                0,
                &[&room_exit],
                &BTreeSet::from([inner_door]),
            )
            .is_none(),
            "component connected to an exit through an openable inner door must stay put"
        );
    }

    #[test]
    fn world_map_exit_beside_a_doorless_arrival_does_not_keep_it_there_and_follows_it() {
        let frame = frame();
        let mut walkable = vec![false; HEXES];
        // Doorless outer ground (rows 60..85, columns 60..80).
        for row in 60..85 {
            for col in 60..80 {
                walkable[row * 200 + col] = true;
            }
        }
        // A courtyard with one door link (rows 95..105, columns 95..105).
        for row in 95..105 {
            for col in 95..105 {
                walkable[row * 200 + col] = true;
            }
        }
        let comps = islands::components(|h| walkable[h as usize]);
        let centre = frame.hex_centre_tile(72 * 200 + 70).expect("centre");
        // The world-map exit beside the walkable hex nearest the entrance
        // point, as phase B puts it.
        let world_grid = vec![74 * 200 + 70, 74 * 200 + 71];
        let town_exits = vec![PlannedTown {
            kind: crate::hub::TownExitKind::Door,
            from: "world map exit".into(),
            door_hex: None,
            grid: world_grid.clone(),
            world: true,
        }];
        let links = vec![PlannedLink {
            kind: LinkKind::Door,
            from: "door".into(),
            door_hex: Some(100 * 200 + 104),
            grid: vec![100 * 200 + 103],
            steps: 1,
            to: (1, 0, 0, 0),
            to_entrance: false,
        }];
        let grids: BTreeSet<i32> = world_grid
            .iter()
            .chain(links[0].grid.iter())
            .copied()
            .collect();
        let cover = Cover::new(&[], &[]);
        let initial = entrance(
            &frame,
            &walkable,
            centre,
            &grids,
            &grids,
            &cover,
            [1, 1],
            crate::cover::SightRule::AnyPixel,
            true,
        )
        .expect("initial entrance");
        let outer = comps.of(initial.hex).expect("on ground");
        assert_eq!(comps.of(world_grid[0]), Some(outer));
        let redirect = |groups: &[&[i32]]| {
            entrance_in_exit_component(
                &frame,
                &walkable,
                centre,
                &grids,
                &grids,
                &cover,
                [1, 1],
                crate::cover::SightRule::AnyPixel,
                &initial,
                0,
                groups,
                &BTreeSet::new(),
            )
        };
        // Counted as a way out, the world-map exit would keep the arrival
        // on the doorless ground.
        let with_world: Vec<&[i32]> = links
            .iter()
            .map(|l| l.grid.as_slice())
            .chain(town_exits.iter().map(|t| t.grid.as_slice()))
            .collect();
        assert!(redirect(&with_world).is_none());
        // Without it, the arrival moves to the courtyard with the door.
        let groups = door_exit_groups(&[], &links, &town_exits);
        assert_eq!(groups, vec![links[0].grid.as_slice()]);
        let (moved, note) = redirect(&groups).expect("moves off the doorless ground");
        let courtyard = comps.of(links[0].grid[0]).expect("door ground");
        assert_eq!(comps.of(moved.hex), Some(courtyard), "{note}");
        assert!(note.contains("1 exits"), "{note}");
        // The world-map exit follows: beside the new arrival, on its
        // ground, off it, its ring and the door's grid.
        let grid = crate::links::world_exit_beside(&frame, &walkable, moved.hex, &grids, 2)
            .expect("a world-map exit beside the new arrival");
        assert!(!grid.is_empty());
        for hex in &grid {
            assert_eq!(comps.of(*hex), Some(courtyard), "{grid:?}");
            assert!(*hex != moved.hex && !walk::neighbours(moved.hex).any(|n| n == *hex));
            assert!(!grids.contains(hex));
            assert!(HexGrid::lattice_distance(moved.hex, *hex).unwrap_or(99) <= 2);
        }
    }
}

#[cfg(test)]
mod pinch_tests {
    use super::*;

    /// Two rooms (columns 100 to 109 and 111 to 120, rows 100 to 109)
    /// joined only through column 110 at row 105.
    fn rooms() -> Vec<bool> {
        let mut walkable = vec![false; HEXES];
        for row in 100..110 {
            for column in (100..110).chain(111..121) {
                walkable[row * 200 + column] = true;
            }
        }
        walkable[105 * 200 + 110] = true;
        walkable
    }

    #[test]
    fn an_object_in_the_only_aisle_is_opened_and_one_elsewhere_is_not() {
        let walkable = rooms();
        let aisle = 105 * 200 + 110;
        let corner = 101 * 200 + 101;
        let opened = pinch_objects(&walkable, &[corner, aisle], &BTreeSet::new());
        assert_eq!(opened, BTreeSet::from([aisle]));
    }

    #[test]
    fn a_person_beside_an_object_makes_the_object_the_only_way() {
        // A second aisle at row 107 where a person stands: the object in
        // the first aisle is still the only free way.
        let mut walkable = rooms();
        let person = 107 * 200 + 110;
        walkable[person as usize] = true;
        let aisle = 105 * 200 + 110;
        assert!(pinch_objects(&walkable, &[aisle], &BTreeSet::new()).is_empty());
        assert_eq!(
            pinch_objects(&walkable, &[aisle], &BTreeSet::from([person])),
            BTreeSet::from([aisle])
        );
    }

    #[test]
    fn of_two_objects_across_one_aisle_only_one_is_opened() {
        let mut walkable = rooms();
        let lower = 106 * 200 + 110;
        walkable[lower as usize] = true;
        let upper = 105 * 200 + 110;
        let opened = pinch_objects(&walkable, &[upper, lower], &BTreeSet::new());
        assert_eq!(opened.len(), 1, "{opened:?}");
    }

    #[test]
    fn a_recessed_console_in_a_3x3_cutout_gets_one_walkable_approach_hex() {
        // 7x7 walkable room around a 3x3 non-walkable console cutout centered
        // on (100, 100): every immediate neighbour of the console is off-navmesh.
        let mut verdicts = vec![Verdict::OffNavmesh; HEXES];
        for r in 97..=103 {
            for c in 97..=103 {
                if (99..=101).contains(&r) && (99..=101).contains(&c) {
                    continue;
                }
                verdicts[r * 200 + c] = Verdict::Walkable;
            }
        }
        let console = 100 * 200 + 100;
        let openable: Vec<bool> = (0..HEXES)
            .map(|h| {
                inside_view_border(h as i32)
                    && h as i32 != console
                    && !matches!(verdicts[h], Verdict::Walkable | Verdict::OffGrid)
            })
            .collect();
        let out = open_approaches(
            &mut verdicts,
            &[(&openable, APPROACH_GROUND_MAX)],
            &[Target::at("console", console)],
        );
        assert!(out.unreachable.is_empty(), "{out:?}");
        assert_eq!(out.opened.len(), 1, "one step reaches the cutout: {out:?}");
        assert!(
            walk::neighbours(console).any(|n| verdicts[n as usize] == Verdict::Walkable),
            "console must now have a walkable neighbour"
        );
    }

    #[test]
    fn overlapping_interior_bands_prefer_first_walkable_within_clamp_radius() {
        let e0 = InteriorBuild::new(7552.0); // band [7512, 7652]
        let e1 = InteriorBuild::new(7616.0); // band [7576, 7716]
        let bands = [(0usize, &e0), (1usize, &e1)];
        let expected_radius = crate::INTERIOR_CLAMP_RADIUS.max(SEPARATE_WING_RADIUS);
        // Separate wing: z = 7616 lies in both bands, and elevation 0 has no
        // walkable ground within SEPARATE_WING_RADIUS, so elevation 1 wins.
        assert_eq!(
            pick_interior_band(&bands, 0.0, 0.0, 7616.0, |e, r| {
                assert_eq!(r, expected_radius);
                e == 1
            }),
            Some(1)
        );
        // Same-room split level (e.g. sunken pit 26 hexes away <= 32): both
        // elevations walk within SEPARATE_WING_RADIUS, so first-matching
        // elevation order (elevation 0) is preserved.
        assert_eq!(
            pick_interior_band(&bands, 0.0, 0.0, 7616.0, |e, r| {
                if e == 0 { r >= 26 } else { true }
            }),
            Some(0)
        );
        // Neither elevation walks within SEPARATE_WING_RADIUS: falls back to first match.
        assert_eq!(
            pick_interior_band(&bands, 0.0, 0.0, 7616.0, |_, _| false),
            Some(0)
        );
        // Critter at z = 7552 lies only in elevation 0's band.
        assert_eq!(
            pick_interior_band(&bands, 0.0, 0.0, 7552.0, |e, _| e == 0),
            Some(0)
        );
    }

    #[test]
    fn secondary_entry_wing_detects_disconnected_entry_component_only() {
        let mut walkable = vec![false; HEXES];
        // Main component: 4x4 block around (100, 100) (16 hexes).
        for r in 100..104 {
            for c in 100..104 {
                walkable[r * 200 + c] = true;
            }
        }
        // Secondary wing: 3x3 block around (110, 110) (9 hexes), disconnected.
        for r in 110..113 {
            for c in 110..113 {
                walkable[r * 200 + c] = true;
            }
        }
        let main_entry = 101 * 200 + 101;
        let wing_entry = 111 * 200 + 111;
        assert!(
            !has_secondary_entry_wing(&walkable, None, [main_entry]),
            "entry only on main component is a single-wing elevation"
        );
        assert!(
            has_secondary_entry_wing(&walkable, None, [main_entry, wing_entry]),
            "entry on a disconnected component identifies a secondary entry wing"
        );
    }
}
