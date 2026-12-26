//! What the slicer is told: the free art entries and the thresholds.

use std::collections::{BTreeMap, BTreeSet};

/// Free entries in each art list: what the base game leaves of the 4,096
/// a FID can address (contracts section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub walls: usize,
    pub scenery: usize,
    pub items: usize,
}

impl Budget {
    /// The free entries of one list.
    pub fn free(&self, category: crate::ArtCategory) -> usize {
        match category {
            crate::ArtCategory::Walls => self.walls,
            crate::ArtCategory::Scenery => self.scenery,
            crate::ArtCategory::Items => self.items,
        }
    }
}

/// What the slicer does when an art list would overflow: steps applied in
/// order, cheapest loss first, each only while a list is still over (see
/// the crate documentation, "Budget"). Every step taken is recorded in
/// [`crate::BudgetReport::ladder`]; only when the last one still does not
/// fit is the run a [`crate::SliceError::FidBudget`]. A run that fits at
/// once is never touched. Each step re-renders the window, so a run that
/// climbs the whole ladder costs a few times a plain one.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetLadder {
    /// Climb at all. Off, an overflow is an error at once.
    pub enabled: bool,
    /// Step 1 (walls): perimeter runs merge up to this many hexes.
    pub perimeter_run: usize,
    /// Step 2 (walls): strips under this many pixels join a neighbour.
    pub min_strip_pixels: usize,
    /// Step 3 (walls to scenery): at most this many sliced models, largest
    /// first, become landmarks.
    pub max_landmarks: usize,
    /// Step 4 (walls, scenery): demote the smallest contributors of an
    /// overflowing list to ground relief, fewest entries first.
    pub demote: bool,
    /// Steps 3 and 4 pick from fresh numbers and re-run at most this many
    /// times each.
    pub max_rounds: usize,
}

impl Default for BudgetLadder {
    fn default() -> Self {
        BudgetLadder {
            enabled: true,
            perimeter_run: 8,
            min_strip_pixels: 192,
            max_landmarks: 64,
            demote: true,
            max_rounds: 4,
        }
    }
}

/// Classification thresholds and slicing options. Lengths are source
/// units after the reference's scale; footprints are counted in hexes
/// (a hex is a quarter of a floor square in area).
///
/// The defaults were tuned on a real desert town window (see the crate
/// documentation); every one can be overridden.
#[derive(Debug, Clone, PartialEq)]
pub struct SlicerConfig {
    /// Model path patterns (normalised: lowercase, `\` separators) whose
    /// references are skipped: effects, markers, light shafts. Every
    /// pattern list is matched by the rules of the `pattern` module: `dir\`
    /// a whole directory, `\name` a segment start, `*name` anywhere, a
    /// plain `name` at a word start, `!text` an exclusion.
    pub skip_patterns: Vec<String>,
    /// Model path patterns rendered as ground relief: rocks, cliffs.
    pub relief_patterns: Vec<String>,
    /// Model path patterns always rendered flat onto the ground, whatever
    /// their height: road pieces whose bounds include a kerb or a slope.
    pub flat_patterns: Vec<String>,
    /// Model path patterns that are one sprite whatever their size:
    /// vegetation, which Fallout 2 also draws as single scenery sprites.
    pub sprite_patterns: Vec<String>,
    /// Leading name prefixes after which a plain pattern also starts a
    /// word: `scol` (static collections: `scolroad…`) and `nv`.
    pub name_prefixes: Vec<String>,
    /// Model path patterns of paved slabs (runways, sidewalks) that are
    /// flattened when lower than `slab_height`, even above `flat_height`,
    /// provided they are slab-shaped: at least `slab_min_width` across
    /// their narrowest side, and (when the triangle area is known) with at
    /// least `slab_min_fill` times their footprint in triangle area. A kerb
    /// or a barrier is narrow, and a kerb ring around a block has little
    /// area for its box, so both stay upright and keep blocking.
    pub slab_patterns: Vec<String>,
    /// Below this height (units), a slab matching `slab_patterns` is flat.
    pub slab_height: f32,
    /// A flattened slab is at least this wide (units) across.
    pub slab_min_width: f64,
    /// ...and its triangle area at least this fraction of its footprint.
    pub slab_min_fill: f64,
    /// Model path patterns of terrain pieces: above `max_sliced_hexes` they
    /// stay ground relief instead of becoming landmarks. Below it they are
    /// classified as usual.
    pub terrain_patterns: Vec<String>,
    /// A mesh above `max_sliced_hexes` that is not terrain (it matches no
    /// relief or terrain pattern) is a landmark: rendered upright, cut into
    /// pieces and placed as scenery (see the crate documentation,
    /// "Landmarks"). Off, it is ground relief as in the first pass.
    pub landmarks: bool,
    /// How far beyond the edges of the engine's map view (640 × 380 under
    /// the 640 × 480 interface) a placed object's hex centre may lie and the
    /// object still be drawn, in pixels: `[left, top, right, bottom]`. The
    /// engine draws an object only when its hex is among the hexes a
    /// refresh visits, a fixed lattice over the view widened by 320 pixels
    /// each side and 240 above and below (the `engine_view` module); every
    /// hex centre within 335, 253, 320 and 230 pixels of the left, top,
    /// right and bottom edge is visited, corners included. The defaults
    /// keep 15 or 16 pixels in hand. A piece's anchor is chosen so that its
    /// hex is visited whenever any of its pixels is in the view.
    pub landmark_reach: [u32; 4],
    /// A landmark piece's drawn extent is at most this many pixels wide and
    /// high before sorting cuts it further. Each side must be less than the
    /// matching sum of `landmark_reach` (left plus right, top plus bottom):
    /// the anchor must lie within the reach of the piece's far edges.
    pub landmark_piece_max: [u32; 2],
    /// A landmark is cut into at most this many pieces, so it costs at
    /// most this many scenery entries per distinct render. Pieces past the
    /// visibility cut are spent on sorting (crate documentation).
    pub landmark_max_pieces: usize,
    /// The screen box of a standing character, `[width, height]` pixels,
    /// its bottom centre on its hex centre: the region a landmark piece is
    /// checked against for sorting.
    pub walker_box: [u32; 2],
    /// A walker's box may hold this many landmark pixels sorted the wrong
    /// way before it counts: specks and antenna tips do not.
    pub landmark_sort_tolerance: usize,
    /// When set, the hexes the map builder can make walkable at all (under
    /// the navmesh and the slope limit, before any blocking): landmark
    /// pieces are sorted for walkers on these hexes (and open hexes) only.
    /// Unset, every hex a landmark does not block counts, which costs more
    /// pieces but assumes nothing.
    pub landmark_walkers: Option<BTreeSet<i32>>,
    /// What to do when an art list would overflow.
    pub ladder: BudgetLadder,
    /// Base kinds that are not static scenery (actors, sounds); skipped.
    pub skip_kinds: Vec<String>,
    /// Base kinds of carried items: one sprite each, in the items list.
    pub item_kinds: Vec<String>,
    /// Base kinds of doors.
    pub door_kinds: Vec<String>,
    /// Base kinds of containers.
    pub container_kinds: Vec<String>,
    /// Below this height (units), a mesh is flattened onto the ground.
    pub flat_height: f32,
    /// At most this footprint (hexes), a scenery mesh is one sprite.
    pub sprite_max_hexes: f64,
    /// A sprite's footprint is also at most this long (units), so a thin
    /// fence or wall section is sliced even when its area is small.
    pub sprite_max_span: f64,
    /// Above this footprint (hexes), a mesh is ground relief, not strips.
    pub max_sliced_hexes: f64,
    /// A mesh whose triangle area is below this fraction of its footprint
    /// area is sparse: wires and cables spanning a huge box. Only meshes
    /// larger than a sprite are tested. 0 turns the test off.
    pub sparse_ratio: f64,
    /// A sparse mesh becomes one scenery sprite (its pole drawn, its wires
    /// riding along) instead of being skipped.
    pub sparse_as_sprite: bool,
    /// A strip with fewer opaque pixels than this is merged into the
    /// nearest strip of the same object.
    pub min_strip_pixels: usize,
    /// Merge runs of interior strip hexes (all six neighbours also own
    /// strips of the object) along a hex row into one strip. Exact for the
    /// engine's row-major draw order; keeps roofs from costing one entry
    /// per floor hex.
    pub merge_interior_runs: bool,
    /// Merge runs of consecutive blocking perimeter hexes along a row into
    /// strips of at most this many hexes. Exact for the same reason; 1
    /// keeps one strip per perimeter hex.
    pub max_perimeter_run: usize,
    /// Geometry this high (units) above the terrain blocks a relief hex.
    pub step_height: f32,
    /// Skip a reference whose enable parent starts it disabled.
    pub follow_enable_parents: bool,
    /// Rotations are rounded to this many radians before they key a render.
    pub rotation_quantum: f32,
    /// Scales are rounded to this before they key a render.
    pub scale_quantum: f32,
    /// Side of the largest window handed to the renderer, in pixels. 1,024
    /// fits the renderer's sample limit at supersample 4; a window it still
    /// refuses is split.
    pub render_tile: u32,
    /// A sliced or sprite render larger than this many pixels is skipped.
    pub max_canvas_pixels: u64,
    /// Height of a flattened mesh, as a fraction of its true height: keeps
    /// the transform invertible and the draw order of its parts stable.
    pub flatten: f32,
    /// Decoded textures kept between renders, in bytes.
    pub texture_cache_bytes: usize,
    /// How many contributors the budget report and error list.
    pub top_contributors: usize,
    /// Hexes the source game's navigation data lets an actor stand on. A
    /// sliced object's bounding footprint does not block them, and they
    /// never merge into a run: a porch or a canopy stays open, with one
    /// strip per hex so that it sorts against whoever stands there.
    pub open_hexes: BTreeSet<i32>,
    /// A surface of a sliced object is a floor when it stands this far
    /// (units, lowest and highest) above the terrain under the object's
    /// origin: above a doorstep's rise, below a table top.
    pub floor_band: [f32; 2],
    /// ...and faces up at least this much (the cosine of its tilt).
    pub floor_min_up: f32,
    /// Floors are kept this many hex steps around an open hex, so the
    /// see-through circle around someone standing there finds floor too.
    pub floor_reach: i32,
    /// Interior mode (an interior cell: no land, one floor, a ceiling cut);
    /// see [`crate::InteriorSlice`]. Off (`None`, the default), nothing
    /// changes.
    pub interior: Option<crate::InteriorSlice>,
    /// The declutter and readability pass ([`crate::DeclutterProfile`],
    /// the `declutter` module): protection, clutter, overhang and shell
    /// pruning, the foreground cutaway, tones, outlines, floor metrics.
    /// Off (`None`, the default), nothing changes;
    /// [`crate::DeclutterProfile::readable`] is the preset.
    pub declutter: Option<crate::DeclutterProfile>,
    /// Furniture footprints and blocking ([`crate::FurnitureRule`], the
    /// `furniture` module): a footprint polygon per free-standing piece of
    /// furniture in [`crate::Sliced::footprints`] for the map builder, and
    /// open hexes that no longer free the hexes under a table or a counter.
    /// Off (`None`, the default), nothing changes.
    pub furniture: Option<crate::FurnitureRule>,
    /// Wire and lattice props and open-backed signs ([`WireRule`]). Off
    /// (`None`, the default), nothing changes.
    pub wire: Option<WireRule>,
    /// A landmark piece that lies beyond the engine's reach (no hex near
    /// enough to anchor it, as for the top of a wall far above the map's
    /// north edge) loses its unreachable pixels instead of turning the
    /// whole landmark into ground relief. Only a landmark that would
    /// otherwise fall back is cut again this way, so every other landmark
    /// is placed exactly as before; the pixels dropped are counted in
    /// [`crate::LandmarkStats::unreachable`]. On by default.
    pub landmark_crop_unreachable: bool,
    /// References (form keys) always flattened onto the ground, whatever
    /// their model and height: the decks and walkways of an upper exterior
    /// level, whose walking surface is that level's ground (the converter's
    /// level runs). Items, doors and containers stay sprites. Empty (the
    /// default), nothing changes.
    pub flat_references: BTreeSet<String>,
    /// References (form keys) always one scenery sprite, whatever their
    /// size and height: a usable object (an activator, a scripted or
    /// script-named reference) that must stay one object of the map with
    /// its own prototype rather than flattened, sliced into wall strips or
    /// cut into landmark pieces; a door among them is never skipped by a
    /// model path pattern (`skip_patterns`). Items, doors and containers
    /// keep their roles;
    /// the other skips (disabled, deleted, outside the cut) still apply.
    /// Empty (the default), nothing changes.
    pub object_references: BTreeSet<String>,
    /// Trigger volumes or meshless references (form keys) that hold a script
    /// but are no trigger: a primitive or meshless usable record whose script
    /// runs no trigger block, only code of its own (`GameMode`, `OnLoad`: a
    /// code box). Each one not deleted and not initially disabled is placed as
    /// one scenery object on the hex of its origin, drawn as one transparent
    /// pixel and non-blocking ([`crate::HOLDER_SOURCE`]), so that its script
    /// runs as an object's; it stays listed among the skipped references
    /// (`trigger volume` or `no mesh`) too (no mesh is drawn). Empty (the
    /// default), nothing changes.
    pub holder_references: BTreeSet<String>,
    /// The ground points (source `x`, `y`) some sprites stand at (form keys),
    /// instead of under their origins: a usable object whose mesh is modelled
    /// far from its origin stands where it is seen. Only its hex goes by it;
    /// it is drawn where it was. Empty (the default), nothing changes.
    pub stands: BTreeMap<String, [f32; 2]>,
    /// Leave out every shape whose alpha property blends it onto the scene
    /// instead of over it ([`blends_onto_scene`]): an untextured multiply
    /// (the vertex coloured shade planes under Fallout 3's Megaton houses)
    /// or any additive glow (window lights, lamp halos). Drawn with
    /// ordinary blending such a shape is a blank white plane. Default
    /// `false`: every shape drawn, as before.
    pub skip_blend_shapes: bool,
    /// Leave out every shape whose texture coordinates all fall within one
    /// texel's worth of the texture ([`fills_flat`]): the whole surface
    /// samples a single colour, a fill box (Moriarty's Saloon in Megaton
    /// holds one of 69 triangles), which the key light draws as a blank
    /// white plane. Default `false`: every shape drawn, as before.
    pub skip_flat_fills: bool,
    /// Leave out every helper shape ([`is_helper_shape`]) of a mesh that has
    /// a shape to show too: a cloth's bones, a trap's trigger box, a
    /// collision outline. The source never draws them; drawn, they are blank
    /// white boxes (the flag in Goodsprings). Default `false`: every shape
    /// drawn, as before.
    pub skip_helper_shapes: bool,
    /// Readability dial `wall_z_scale`: the height of every sliced
    /// reference whose base kind is in [`SlicerConfig::wall_kinds`] (walls
    /// and building shells; never a landmark, a sprite, a door, an item or
    /// relief) is drawn scaled by this about its anchor (the terrain under
    /// its origin, or the floor indoors), so its roofs and upper storeys
    /// move down with it. The ceiling cut and the floor bake work on the
    /// source heights first; the cutaway's kerb keeps its drawn height.
    /// Walkability does not change. 1 (the default): drawn as before.
    pub wall_z_scale: f32,
    /// The base kinds whose sliced references [`SlicerConfig::wall_z_scale`]
    /// compresses: `STAT` and `SCOL`.
    pub wall_kinds: Vec<String>,
    /// Readability dial `units_per_hex`: the horizontal scale an item sprite
    /// (`Role::Item`) is drawn with, so that it keeps its size when the
    /// projection spreads the ground out (the map's units per hex over the
    /// calibration's). 1 (the default): drawn as before.
    pub item_scale: f32,
    /// Target B, the painted backdrop ([`BackdropConfig`], the `backdrop`
    /// module): the static architecture and non-interactive props of the
    /// elevation are painted into one image with a hex depth and a fade bit
    /// per pixel ([`crate::Sliced::backdrop`]) instead of being cut into
    /// strips; only interactive references stay art and placements. Off
    /// (`None`, the default, Target A), nothing changes.
    pub backdrop: Option<BackdropConfig>,
}

/// Target B's painting options (`docs/contracts.md` section 12.2; the
/// `backdrop` module has the rules).
#[derive(Debug, Clone, PartialEq)]
pub struct BackdropConfig {
    /// Source units above the storey's floor: solid geometry of sliced
    /// objects and landmarks (indoors, of everything painted) above it is
    /// clipped away triangle by triangle, so a wall keeps its lower part
    /// with a clean cut and upper decks, beams and roofs vanish; one-sided
    /// downward faces above the floor band (undersides, soffits) are dropped
    /// with it. Indoors the lower of this and the interior's own
    /// `cut_height` holds. `None`: no cut outdoors, the interior's indoors.
    pub ceiling_cut_z: Option<f32>,
    /// Set the fade bit on foreground pixels (module documentation).
    pub fade: bool,
    /// Upright geometry at most this high (source units above its floor)
    /// never fades: kerbs, low walls, the foot of every wall.
    pub fade_kerb_z: f32,
    /// Legibility lighting before quantizing (`foundry_render::Lighting`);
    /// the identity by default.
    pub lighting: foundry_render::Lighting,
    /// References (form keys) that stay ordinary objects besides doors,
    /// containers and items: the map builder's interactive set. One that
    /// would be sliced, a landmark or ground is placed as one scenery
    /// sprite instead.
    pub interactive: BTreeSet<String>,
    /// Base kinds that stay ordinary objects the same way (`TERM`).
    pub interactive_kinds: Vec<String>,
    /// The storey floor's source height the ceiling cut is measured from.
    /// `None`: each reference's own ground (the interior floor, or the
    /// terrain under its origin, or its origin where there is none).
    pub floor_z: Option<f32>,
    /// Ordered dither strength (Oklab lightness) of the painted image, at
    /// absolute map screen coordinates; 0 is none.
    pub dither_strength: f32,
    /// Also paint the floor-only plane [`crate::BackdropStatics::under_floor`]:
    /// every floor-scene pixel the image classifies as floor, coloured as
    /// the visible floor is (same tones, lighting, route tone, palette and
    /// dither), whether or not upright geometry hides it. The floor tiles
    /// under fade pixels are made from it (`map_terrain::build_fade_floor`).
    /// Off (the default): `under_floor` is `None` and nothing else changes.
    pub under_floor: bool,
    /// The local floor the ceiling cut is measured from, at every
    /// fragment's own `(x, y)` ([`crate::FloorField`]): with it, every
    /// painted reference the cut reaches (sliced objects, landmarks and
    /// scenery sprites; indoors everything) is clipped against
    /// `floor_field(x, y) + ceiling_cut_z` per triangle, its triangles
    /// first split until no edge is longer than two field cells where they
    /// cross the cut. Where the field has no height (no fallback) the cut
    /// is measured as without it. `None` (the default): as before.
    pub floor_field: Option<crate::FloorField>,
    /// The coherent routes' corridor tone and clearance
    /// ([`crate::RouteTone`]). `None` (the default): as before.
    pub routes: Option<crate::RouteTone>,
    /// Leave out *bare* shapes ([`is_bare_shape`]): no texture in any slot,
    /// no shader property, no alpha property, vertex colours. The engine
    /// never shows them (filler slabs inside a closed building shell, such
    /// as the apron under a shop front's windows); this renderer would draw
    /// them with its white texel, lit, as a near-white band once the cut
    /// opens the shell. On by default (a Target B fix: the white kerb strip
    /// along a shop front); Target A never reads it.
    pub drop_bare_shapes: bool,
    /// Leave out shadow skirts ([`is_shadow_skirt`]) from the painted
    /// statics and the floor-only plane (on by default: drawn, they are an
    /// opaque black band where the game shows a soft contact shadow).
    pub drop_shadow_skirts: bool,
    /// How the elevation's floor is laid on the hex plane
    /// ([`crate::FloorMode`]). [`crate::FloorMode::AsBuilt`] (the default):
    /// as before, every reference on its own ground.
    /// [`crate::FloorMode::NavmeshFlat`]: every painted vertex is lowered by
    /// the floor reference under it before the projection (the `flat`
    /// module), so every walkable surface lies on the one hex plane.
    pub floor_mode: crate::FloorMode,
    /// Flattened ([`crate::FloorMode::NavmeshFlat`]), these references
    /// (form keys as printed) are lowered as one piece by the floor
    /// reference at their own `(x, y)` instead of vertex by vertex: an
    /// upright structure that carries no walk keeps its true shape where
    /// the floor reference bends under it; only the walk surfaces are
    /// flattened. Empty (the default): nothing changes.
    pub rigid: BTreeSet<String>,
    /// A local cutaway over a hub pocket's arrival corridor
    /// ([`ArrivalCutaway`]): flattened, the listed references are cut where
    /// they would stand in front of a walker on a corridor hex. `None` (the
    /// default): nothing changes.
    pub arrival_cutaway: Option<ArrivalCutaway>,
    /// The authoritative floorplate ([`crate::Floorplate`]): its walkable
    /// hexes are the ground truth for floor (nothing but floor paints depth
    /// 0 over them), and their boundary gets the contact-shadow kerb and
    /// threshold frame of `foundry_render::FloorplateShade`. `None` (the
    /// default): as before.
    pub floorplate: Option<crate::Floorplate>,
    /// Structural filtering of overhead decks and their supports
    /// ([`crate::StructureFilter`], the `structure` module). `None` (the
    /// default): every painted reference is kept whole.
    pub structure: Option<crate::StructureFilter>,
    /// Exit grids stamped into the painted floor
    /// (`foundry_render::ExitStamp`): each exit hex filled lightly and
    /// outlined in a dark red-brown in its exact screen outline, adjacent
    /// ones merged into one bordered patch, on floor pixels (and the
    /// floor-only plane) after the lighting, the kerbs and the threshold
    /// frames. The ground image takes the same marks
    /// (`map_terrain::build_ground_image_with_exits`). Empty (the default):
    /// nothing changes.
    pub exit_marks: Vec<foundry_render::ExitMark>,
    /// A single-level pocket ([`crate::Pocket`], the `structure` module,
    /// "Pockets"): walk-like geometry that rises from this level's floor
    /// to a level the map does not hold (ramps, stairs, inclined walkways,
    /// upper decks' accessible-looking surfaces) is left out. `None` (the
    /// default): nothing changes.
    pub pocket: Option<crate::Pocket>,
    /// The exit door rule ([`crate::doors`]): a teleport door whose own
    /// model is bare takes the model of the static placed with its
    /// transform as its sprite when that fits one object, else the static
    /// stays painted; listed in [`crate::BackdropStats::door_twins`]. Off
    /// (the default): nothing changes.
    pub exit_door_twins: bool,
    /// Cut caps (the `backdrop` module, "Cut caps"): what the ceiling cut
    /// opens is drawn solid with a light lip at the cut, never a jagged
    /// dark strip of inner faces. Off (the default): nothing changes.
    pub cut_caps: bool,
    /// Placed water surfaces (`PWAT` -> `WATR`, contracts 14.227): base form
    /// key (as printed) to its decoded `WATR` visual look. References whose
    /// base is listed here are painted as flat translucent water rather than
    /// blank white helper meshes, keeping depth 0 on open water so actors
    /// standing in it stay visible. Empty (the default): nothing changes.
    pub water_types: BTreeMap<String, foundry_render::WaterLook>,
    /// Cell water (`CELL` `HAS_WATER` + `XCLW`/`XCWT` or worldspace water
    /// defaults, contracts 14.227): tints painted static surfaces strictly
    /// below the cell's water plane (indoors only when the water plane lies
    /// below the storey's ceiling cut, never painting void outside walls).
    /// `None` (the default): nothing changes.
    pub cell_water: Option<foundry_render::CellWaterMap>,
}

/// A local archway cut over a corridor (the `backdrop` module, "Arrival
/// cutaway"). Each corridor hex has a figure box on screen: its centre's
/// column `half_width_px` either side, from `figure_px` above the centre to
/// [`ARRIVAL_FIGURE_FOOT_PX`] below it (where a walker standing there is
/// drawn). A point of a listed reference whose ground lies in front of the
/// hex (lower on screen) within the box's columns is cut at the height at
/// which it would rise into the box (at least `min_cut_z` above the plane);
/// a point over the hex itself at `min_cut_z`. The cut follows the
/// reference's own geometry (split along the varying height, the opened
/// faces drawn as cut caps), so a gateway or a wall in front of the way is
/// opened there only and stands whole elsewhere.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArrivalCutaway {
    /// The corridor's hexes (any order).
    pub hexes: Vec<i32>,
    /// The references the cut applies to (form keys as printed).
    pub references: BTreeSet<String>,
    /// Half the figure box's width, pixels.
    pub half_width_px: f32,
    /// The figure box's height above the hex centre, pixels.
    pub figure_px: f32,
    /// The lowest cut, source units above the plane.
    pub min_cut_z: f32,
}

/// How far below a corridor hex's centre its figure box reaches, pixels
/// (the hex's lower half: a walker's feet).
pub const ARRIVAL_FIGURE_FOOT_PX: f32 = 8.0;

/// A shape [`BackdropConfig::drop_bare_shapes`] leaves out: every texture
/// slot empty, no shader property, no alpha property, and vertex colours.
pub fn is_bare_shape(primitive: &nif::Primitive) -> bool {
    let m = &primitive.material;
    m.textures.iter().all(String::is_empty)
        && m.shader.is_none()
        && m.alpha_flags.is_none()
        && primitive.colors.is_some()
}

/// A shape [`SlicerConfig::skip_helper_shapes`] leaves out: every texture
/// slot empty, no shader property and no alpha property, so the source has
/// nothing to draw it with. A water surface is one too, but the only shape of
/// its mesh.
pub fn is_helper_shape(primitive: &nif::Primitive) -> bool {
    let m = &primitive.material;
    m.textures.iter().all(String::is_empty) && m.shader.is_none() && m.alpha_flags.is_none()
}

impl Default for BackdropConfig {
    fn default() -> Self {
        BackdropConfig {
            ceiling_cut_z: None,
            fade: true,
            fade_kerb_z: 60.0,
            lighting: foundry_render::Lighting::IDENTITY,
            interactive: BTreeSet::new(),
            rigid: BTreeSet::new(),
            arrival_cutaway: None,
            interactive_kinds: strings(&["TERM"]),
            floor_z: None,
            dither_strength: quantize::Dither::DEFAULT_STRENGTH,
            under_floor: false,
            floor_field: None,
            routes: None,
            drop_bare_shapes: true,
            drop_shadow_skirts: true,
            floor_mode: crate::FloorMode::AsBuilt,
            floorplate: None,
            structure: None,
            exit_marks: Vec::new(),
            pocket: None,
            exit_door_twins: false,
            cut_caps: false,
            water_types: BTreeMap::new(),
            cell_water: None,
        }
    }
}

impl BackdropConfig {
    fn validate(&self) -> Result<(), String> {
        if self
            .ceiling_cut_z
            .is_some_and(|z| !(z.is_finite() && z > 0.0))
        {
            return Err("backdrop ceiling_cut_z must be finite and positive".into());
        }
        if !(self.fade_kerb_z.is_finite() && self.fade_kerb_z >= 0.0) {
            return Err("backdrop fade_kerb_z must be finite and not negative".into());
        }
        if self.floor_z.is_some_and(|z| !z.is_finite()) {
            return Err("backdrop floor_z must be finite".into());
        }
        if !(self.dither_strength.is_finite() && self.dither_strength >= 0.0) {
            return Err("backdrop dither_strength must be finite and not negative".into());
        }
        if let Some(field) = &self.floor_field {
            field.validate()?;
        }
        if let Some(routes) = &self.routes {
            routes.validate()?;
        }
        if let crate::FloorMode::NavmeshFlat(reference) = &self.floor_mode {
            reference.validate()?;
        }
        if let Some(plate) = &self.floorplate {
            plate.validate()?;
        }
        if let Some(pocket) = &self.pocket {
            pocket.validate()?;
        }
        if let Some(structure) = &self.structure {
            structure.validate()?;
        }
        self.lighting.validate().map_err(|e| e.to_string())
    }
}

/// The brightest vertex colour channel (0 to 1) of a shadow skirt
/// ([`is_shadow_skirt`]).
pub const SKIRT_MAX_RGB: f32 = 0.12;

/// A *shadow skirt*: a soft contact shadow baked as geometry under a prop
/// (shelves, cases, freezers, columns). Alpha-blended (the blend mode or the
/// alpha property's blending bit), vertex colours on every vertex no
/// brighter than [`SKIRT_MAX_RGB`] in any channel, and no texture: every
/// slot empty, or the first one a single texel or all white (at least 250
/// in every channel) in `textures`. The game blends it over the floor as a
/// darkening that fades out; this renderer alpha-tests blended shapes, so
/// it would paint an opaque black band. Under Target B it is left out of
/// the painted statics and the floor-only plane
/// ([`BackdropConfig::drop_shadow_skirts`]); the floorplate's kerbs and the
/// lighting carry contact shadow instead.
pub fn is_shadow_skirt(
    primitive: &nif::Primitive,
    textures: &dyn foundry_render::TextureSource,
) -> bool {
    let m = &primitive.material;
    let blended = m.alpha == nif::AlphaMode::Blend || m.alpha_flags.is_some_and(|f| f & 1 != 0);
    if !blended {
        return false;
    }
    let Some(colors) = primitive.colors.as_ref().filter(|c| !c.is_empty()) else {
        return false;
    };
    if !colors
        .iter()
        .all(|c| c[..3].iter().all(|v| v.is_finite() && *v <= SKIRT_MAX_RGB))
    {
        return false;
    }
    match m.textures.iter().find(|t| !t.is_empty()) {
        None => true,
        Some(_) if m.textures.first().is_none_or(String::is_empty) => false,
        Some(path) => textures.texture(path).is_some_and(|t| {
            (t.width == 1 && t.height == 1)
                || t.rgba.chunks(4).all(|px| px[..3].iter().all(|v| *v >= 250))
        }),
    }
}

/// Whether a material blends by multiplying what is behind it: blending
/// on (bit 0 of the alpha property's flags), with the source and
/// destination factors (bits 1 to 4 and 5 to 8: 0 one, 1 zero, 2 source
/// colour, 4 destination colour) of a multiply.
pub fn multiplies(material: &nif::Material) -> bool {
    let Some(flags) = material.alpha_flags else {
        return false;
    };
    let src = (flags >> 1) & 0xf;
    let dst = (flags >> 5) & 0xf;
    flags & 1 != 0 && matches!((src, dst), (1, 2) | (4, 1))
}

/// Whether a material adds itself to what is behind it: blending on and
/// the destination factor one (a glow).
pub fn adds(material: &nif::Material) -> bool {
    material
        .alpha_flags
        .is_some_and(|flags| flags & 1 != 0 && (flags >> 5) & 0xf == 0)
}

/// The widest texture-coordinate span (either axis) of a flat fill
/// ([`fills_flat`]): under a texel of a 1,024-texel texture.
pub const FLAT_FILL_SPAN: f32 = 1.0 / 1024.0;

/// [`SlicerConfig::skip_flat_fills`]: a textured shape of at least 8
/// triangles whose texture coordinates span less than [`FLAT_FILL_SPAN`]
/// on both axes.
pub fn fills_flat(primitive: &nif::Primitive) -> bool {
    if primitive.material.textures.iter().all(String::is_empty) || primitive.indices.len() < 24 {
        return false;
    }
    let Some(uvs) = &primitive.uvs else {
        return false;
    };
    if uvs.is_empty() {
        return false;
    }
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for uv in uvs {
        for k in 0..2 {
            lo[k] = lo[k].min(uv[k]);
            hi[k] = hi[k].max(uv[k]);
        }
    }
    (0..2).all(|k| hi[k] - lo[k] < FLAT_FILL_SPAN)
}

/// [`SlicerConfig::skip_blend_shapes`]: an untextured multiply, or any
/// additive shape.
pub fn blends_onto_scene(material: &nif::Material) -> bool {
    adds(material) || (material.textures.iter().all(String::is_empty) && multiplies(material))
}

/// Thin wire and lattice props (shopping carts, wire baskets, grates). A
/// cart is one alpha-tested primitive whose texture is about half
/// transparent; at the mip level a sprite a few dozen pixels across
/// samples, the averaged alpha sits at the material's cutoff (0.502), so
/// the basket fails the test and only the solid tubes of the frame are
/// left: brown scribbles on the floor. A wire prop is found by rendering
/// it twice (its materials' cutoffs against `cutoff`) and drawn at
/// `cutoff`, whole (indoors none of it is baked into the floor), or
/// dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct WireRule {
    /// A scenery sprite whose surface is at least this share (by triangle
    /// area) alpha-tested ([`crate::masked_share`])...
    pub min_masked_share: f64,
    /// ...and whose render with its materials' cutoffs keeps at most this
    /// share of the opaque pixels a render at `cutoff` has (its lattice
    /// vanishes under the alpha test; a poster's torn edge or a leaf card
    /// keeps nearly all of them) is a wire prop...
    pub max_kept: f64,
    /// ...as is a sprite whose model matches these patterns.
    pub patterns: Vec<String>,
    /// A wire prop is rendered with this alpha cutoff instead of its
    /// material's, so its lattice reads as a solid surface of its colour,
    /// drawn whole (indoors, none of it is baked into the floor).
    pub cutoff: f32,
    /// Instead, drop wire props ([`crate::SkipReason::Wire`]).
    pub drop: bool,
    /// Model patterns that are never wire props: soft-edged decals, whose
    /// alpha fades rather than cuts.
    pub exclude_patterns: Vec<String>,
    /// Outdoors, models drawn with both faces of every triangle (a sign a
    /// fixed camera sees from behind). Indoors a sign's back faces a wall,
    /// so they keep their materials' culling. Empty by default: the
    /// store-roof letters this was meant for are part of the building's
    /// own mesh, not a sign reference.
    pub two_sided_patterns: Vec<String>,
}

impl Default for WireRule {
    fn default() -> Self {
        WireRule {
            min_masked_share: 0.5,
            max_kept: 0.6,
            patterns: Vec::new(),
            cutoff: 0.1,
            drop: false,
            exclude_patterns: strings(&["*blood", "*decal", "*stain", "*splatter", "*graf"]),
            two_sided_patterns: Vec::new(),
        }
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

impl Default for SlicerConfig {
    fn default() -> Self {
        SlicerConfig {
            skip_patterns: strings(&[
                "effects\\",
                "*marker",
                "fx\\",
                "\\fx",
                "*lightbeam",
                "*godray",
            ]),
            relief_patterns: strings(&[
                "rock",
                "cliff",
                "canyon",
                "boulder",
                "mesa",
                "rubble",
                "!rocket",
                "!bouldercity",
            ]),
            flat_patterns: strings(&[
                "road",
                "*decal",
                "tracks",
                "parkinglot",
                "!roadsign",
                "!roadblock",
            ]),
            sprite_patterns: strings(&[
                "trees\\", "plants\\", "creosote", "*shrub", "*bush", "*cactus", "!ambush",
            ]),
            name_prefixes: strings(&["nv", "scol"]),
            slab_patterns: strings(&[
                "runway",
                "sidewalk",
                "tarmac",
                "taxiway",
                "helipad",
                "airstrip",
                "pavement",
                "!sidewalkcurb",
                "!sidewalkkerb",
            ]),
            slab_height: 48.0,
            slab_min_width: 140.0,
            slab_min_fill: 0.9,
            terrain_patterns: strings(&["landscape\\", "terrain", "plateau", "dune"]),
            landmarks: true,
            landmark_reach: [320, 238, 304, 214],
            landmark_piece_max: [512, 352],
            landmark_max_pieces: 160,
            walker_box: [48, 80],
            landmark_sort_tolerance: 24,
            landmark_walkers: None,
            ladder: BudgetLadder::default(),
            skip_kinds: strings(&["NPC_", "CREA", "LVLN", "LVLC", "SOUN", "IDLM", "ASPC"]),
            item_kinds: strings(&[
                "ALCH", "AMMO", "ARMO", "BOOK", "CCRD", "CHIP", "CMNY", "IMOD", "KEYM", "MISC",
                "NOTE", "WEAP",
            ]),
            door_kinds: strings(&["DOOR"]),
            container_kinds: strings(&["CONT"]),
            flat_height: 35.0,
            sprite_max_hexes: 2.0,
            sprite_max_span: 150.0,
            max_sliced_hexes: 2_500.0,
            sparse_ratio: 0.15,
            sparse_as_sprite: true,
            min_strip_pixels: 48,
            merge_interior_runs: true,
            max_perimeter_run: 3,
            step_height: 16.0,
            follow_enable_parents: true,
            rotation_quantum: 1.0e-4,
            scale_quantum: 1.0e-4,
            render_tile: 1024,
            max_canvas_pixels: 48_000_000,
            flatten: 1.0e-3,
            texture_cache_bytes: 512 << 20,
            top_contributors: 12,
            open_hexes: BTreeSet::new(),
            floor_band: [8.0, 80.0],
            floor_min_up: 0.9,
            floor_reach: 2,
            interior: None,
            declutter: None,
            furniture: None,
            wire: None,
            landmark_crop_unreachable: true,
            flat_references: BTreeSet::new(),
            object_references: BTreeSet::new(),
            holder_references: BTreeSet::new(),
            stands: BTreeMap::new(),
            skip_blend_shapes: false,
            skip_flat_fills: false,
            skip_helper_shapes: false,
            wall_z_scale: 1.0,
            wall_kinds: strings(&["STAT", "SCOL"]),
            item_scale: 1.0,
            backdrop: None,
        }
    }
}

impl SlicerConfig {
    /// Drops the primitives this configuration does not draw
    /// ([`SlicerConfig::skip_blend_shapes`], [`SlicerConfig::skip_flat_fills`],
    /// [`SlicerConfig::skip_helper_shapes`])
    /// and measures what is left: the facts every reference of the mesh is
    /// classified by.
    pub fn mesh_facts(&self, mesh: &mut nif::StaticMesh) -> crate::MeshFacts {
        if self.skip_blend_shapes {
            mesh.primitives.retain(|p| !blends_onto_scene(&p.material));
        }
        if self.skip_flat_fills {
            mesh.primitives.retain(|p| !fills_flat(p));
        }
        if self.skip_helper_shapes && !mesh.primitives.iter().all(is_helper_shape) {
            mesh.primitives.retain(|p| !is_helper_shape(p));
        }
        crate::MeshFacts::of(mesh)
    }

    pub(crate) fn validate(&self) -> Result<(), crate::SliceError> {
        let bad = |what: &str| Err(crate::SliceError::Config(what.to_owned()));
        if !(self.flat_height.is_finite() && self.flat_height >= 0.0) {
            return bad("flat_height must be a finite, non-negative length");
        }
        if !(self.sprite_max_hexes.is_finite() && self.sprite_max_hexes >= 0.0) {
            return bad("sprite_max_hexes must be finite and non-negative");
        }
        if self.max_sliced_hexes.is_nan() || self.max_sliced_hexes < self.sprite_max_hexes {
            return bad("max_sliced_hexes must be at least sprite_max_hexes");
        }
        if !(self.sparse_ratio.is_finite() && self.sparse_ratio >= 0.0) {
            return bad("sparse_ratio must be finite and non-negative");
        }
        if !(self.step_height.is_finite() && self.step_height >= 0.0) {
            return bad("step_height must be finite and non-negative");
        }
        if !(self.rotation_quantum.is_finite() && self.rotation_quantum > 0.0)
            || !(self.scale_quantum.is_finite() && self.scale_quantum > 0.0)
        {
            return bad("rotation_quantum and scale_quantum must be positive");
        }
        if !(self.floor_band.iter().all(|v| v.is_finite())
            && self.floor_band[0] <= self.floor_band[1]
            && self.floor_min_up > 0.0
            && self.floor_min_up <= 1.0
            && self.floor_reach >= 0)
        {
            return bad(
                "floor_band must rise, floor_min_up be in (0, 1] and floor_reach not negative",
            );
        }
        if !(self.flatten.is_finite() && self.flatten > 0.0 && self.flatten <= 1.0) {
            return bad("flatten must be in (0, 1]");
        }
        if !(self.slab_height.is_finite()
            && self.slab_min_width.is_finite()
            && self.slab_min_fill.is_finite())
        {
            return bad("slab_height, slab_min_width and slab_min_fill must be finite");
        }
        if self.landmark_max_pieces == 0 {
            return bad("landmark_max_pieces must be at least 1");
        }
        if !(self.wall_z_scale.is_finite() && self.wall_z_scale > 0.0)
            || !(self.item_scale.is_finite() && self.item_scale > 0.0)
        {
            return bad("wall_z_scale and item_scale must be finite and positive");
        }
        let [left, top, right, bottom] = self.landmark_reach.map(u64::from);
        let [width, height] = self.landmark_piece_max.map(u64::from);
        if width == 0 || height == 0 || width >= left + right || height >= top + bottom {
            return bad(
                "landmark_piece_max must be positive and less than landmark_reach's left + right \
                 and top + bottom",
            );
        }
        if self.walker_box.contains(&0) {
            return bad("walker_box must be positive");
        }
        if let Some(interior) = &self.interior {
            interior
                .validate()
                .map_err(|e| crate::SliceError::Config(e.to_owned()))?;
        }
        if let Some(f) = &self.furniture {
            f.validate().map_err(crate::SliceError::Config)?;
        }
        if let Some(w) = &self.wire
            && !(w.min_masked_share.is_finite()
                && w.cutoff.is_finite()
                && w.max_kept.is_finite()
                && (0.0..=1.0).contains(&w.cutoff))
        {
            return bad("wire min_masked_share must be finite and cutoff in 0..=1");
        }
        if let Some(b) = &self.backdrop {
            b.validate().map_err(crate::SliceError::Config)?;
        }
        if let Some(profile) = &self.declutter {
            profile.validate().map_err(crate::SliceError::Config)?;
            if let (Some(shell), Some(interior)) = (&profile.shell_cut, &self.interior)
                && shell.cut_height < interior.cut_height
                && shell.cut_height <= interior.floor_band[1]
            {
                return bad("declutter shell cut_height must stay above the floor band");
            }
        }
        Ok(())
    }

    /// The first pattern of `patterns` matching the normalised `model`.
    pub(crate) fn matches(&self, patterns: &[String], model: &str) -> Option<String> {
        crate::pattern::first_match(patterns, model, &self.name_prefixes)
    }
}
