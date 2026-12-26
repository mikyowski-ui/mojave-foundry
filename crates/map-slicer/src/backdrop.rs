//! Target B: the elevation painted as one image with a hex depth and a
//! fade bit per pixel (`docs/contracts.md` section 12;
//! [`crate::SlicerConfig::backdrop`]).
//!
//! **What is painted.** Every reference Target A would slice, make a
//! landmark, bake in relief or place as a scenery sprite. Doors,
//! containers, items and the interactive set ([`BackdropConfig::interactive`]
//! and `interactive_kinds`) stay ordinary art and placements, made by the
//! same run as Target A's (no budget ladder: the painted references take no
//! entry); an interactive reference that would have been sliced, a landmark
//! or ground is one scenery sprite instead. Flat ground meshes stay the
//! ground overlays of [`crate::Sliced::overlays`], baked exactly as Target A
//! bakes them (they lie under everything upright, so the ground image is
//! where they belong).
//!
//! **One scene.** Each painted reference is placed in map screen space with
//! its origin on the terrain under it (or the interior floor), as the
//! overlays are, and the whole elevation is rendered window by window
//! (`render_tile` pixels a side, plus a one pixel margin) with one depth
//! test across every object: no per-object canvases, no strip seams, no
//! rounding of positions to pixels. Every pixel is decided from its own
//! render data alone (and its direct neighbours' depths, for the normal),
//! so the image does not depend on how it is cut into windows.
//!
//! **Floor split and ceiling cut.** Each mesh is split per triangle
//! (`interior::split_at`): triangles facing up (`floor_min_up`) whose
//! corners all lie under `floor_band[1]` above the reference's ground
//! (indoors, inside the interior's own floor band) are *floor candidates*,
//! rendered in a scene of their own; the rest is *upright*. With a ceiling
//! cut ([`BackdropConfig::ceiling_cut_z`], above the storey floor
//! [`BackdropConfig::floor_z`] or the reference's own ground) the upright
//! part of sliced objects, landmarks and scenery sprites (indoors, of every
//! painted reference; outdoors not ground relief) is clipped against the cut plane triangle by triangle, so a
//! wall keeps its lower part with a straight top and decks, stilts above the
//! cut, beams, braces and roofs vanish; one-sided downward faces above the
//! floor band (undersides, soffits) are dropped too. A pixel shows the
//! floor scene when its depth is within 0.02 m of the upright scene's or
//! nearer.
//!
//! **Depth rule.** Every painted pixel is unprojected through its depth to
//! its surface point; `P` is the hex under that point dropped to the ground
//! (as strips find their hex). A floor-scene pixel gets depth 0 (drawn
//! under every object) indoors always, and outdoors when its surface is at
//! most `floor_band[0]` above its ground, or when `P` is not a wall hex and
//! lies within `floor_reach` of a walkable hex (Target A's floor-piece
//! rule). Every other pixel is upright and gets `B + 1`, where `B` is `P`
//! when `P` is a wall hex; otherwise the wall hex among `P`'s six neighbours
//! nearest the surface point (the face of a wall standing on the border of
//! its own hex, which a critter in front could otherwise stand on); and
//! otherwise `P` itself (eaves, canopies, props that do not block). The
//! engine draws the group of `B` after the objects on hexes up to `B` and
//! before later ones, so a critter on a hex after `B` (in front of the wall,
//! counter or shelf) is drawn over it and one on a hex before it (behind)
//! is hidden, and a wall's own pixels sit on a hex nobody can stand on.
//!
//! **Wall hexes.** Where painted upright geometry blocks: for a sliced
//! object, the hexes within 0.3 floor squares of the ground outline of one
//! of its triangles (after the cut) reaching more than `step_height` above
//! its ground, and within 0.3 squares of its bounding footprint (Target A's
//! strip rule), open hexes excepted unless the furniture rule's body keeps
//! them; for a landmark and for relief, the hexes under a high triangle as
//! Target A (outline reach when the cut removed triangles, or indoors), a
//! landmark's open hexes excepted; for a scenery sprite, the hex under its
//! origin.
//!
//! **Fade rule.** With [`BackdropConfig::fade`], an upright pixel whose
//! surface stands more than `fade_kerb_z` above its ground gets the fade
//! bit when the ground hex under the pixel itself is walkable, or when the
//! pixel lies inside the walker box (`walker_box`, bottom centre on the hex
//! centre) of a walkable hex numbered below `B`: a walker there is drawn
//! before the pixel, so the pixel would hide them. Walkable hexes are the
//! declutter walkers, else `open_hexes` with `landmark_walkers`, wall hexes
//! excepted; with none known, every hex that is not a wall hex. The engine
//! dissolves a faded pixel only when `B` is past the player's hex, so
//! tagging generously costs nothing; floor pixels and kerbs never fade.
//!
//! **Colour.** The declutter pass's floor and props tones (when it is on),
//! the route tone on floor pixels (below), then [`BackdropConfig::lighting`]
//! with each pixel's surface (floor pixels face up and are walkable; an
//! upright pixel's upward normal component is read from its neighbours'
//! depths), then the palette map with every index above 228 reserved and
//! ordered dither at absolute map screen coordinates. A painted pixel is
//! never index 0.
//!
//! **Bare shapes.** With [`BackdropConfig::drop_bare_shapes`] (on by
//! default) every primitive [`crate::is_bare_shape`] finds (no texture, no
//! shader property, no alpha property, vertex colours) is left out of the
//! painted meshes before anything else: filler the engine never shows,
//! such as the apron slab inside a shop front, which the renderer's white
//! texel would paint as a bright band once the cut opens the shell.
//!
//! **Shadow skirts.** With [`BackdropConfig::drop_shadow_skirts`] (on by
//! default) every [`crate::is_shadow_skirt`] shape (alpha-blended, near-black
//! vertex colours, no texture or a white or single-texel one: the soft
//! contact shadow under a shelf or a case) is left out the same way, of the
//! statics and so of the floor-only plane: alpha-tested it would paint an
//! opaque black band. Counted in `shadow_skirts`.
//!
//! **Floor-only plane.** With [`BackdropConfig::under_floor`], each window
//! also keeps every pixel of the floor scene that the floor rule above
//! makes floor (whether or not the upright scene hides it), coloured by
//! exactly the floor pipeline (floor tone, route tone, lighting as
//! [`Surface::FLOOR`], the same palette map and dither at the same
//! coordinates): [`crate::BackdropStatics::under_floor`]. Where the floor
//! is the visible surface the two planes hold the same index.
//!
//! **Local floor.** With [`BackdropConfig::floor_field`] (and with a
//! corridor clearance, [`crate::RouteTone::clearance_cut_z`]) the cut of
//! a reference is no longer one height: at every corner `p` of its
//! triangles it is `min(F(p) + ceiling_cut_z, caps)`, `F(p)` the field's
//! floor under `p` (the reference's own ground where the field has none),
//! the caps the interior's own cut height and a shell cut, and over a
//! corridor hex at most `F(p) + clearance_cut_z`. A triangle reaching above
//! the lowest cut near its corners is halved along its longest edge while
//! that edge is longer than two field cells (one floor square without a
//! field), then clipped along the line where its height meets the cut.
//! Splits are then made per reference, not shared.
//!
//! **Routes.** With [`BackdropConfig::routes`] ([`crate::RouteTone`]),
//! floor pixels take `foundry_render::Walkway`'s tone at the corridor
//! weight of their surface point (full on a corridor hex, falling softly
//! to nothing about one and a half hexes past its edge; calmer and darker
//! away from it), and an upright pixel standing on the camera's side of a
//! corridor hex (the hex under the pixel on screen, or a walker box over
//! the pixel, belongs to a corridor hex numbered at most its group hex)
//! gets the fade bit whatever its height. Threshold hexes take the
//! corridor's tone and are not faded in front of.
//!
//! **Flattened floorplates.** With [`BackdropConfig::floor_mode`]
//! `NavmeshFlat`, every painted reference is baked in place and lowered by
//! the floor reference under each vertex (the `flat` module) before it is
//! split and drawn with an identity transform under the anchor
//! `(x_west, y_north, 0)`: the floor band, the cut (and the corridor
//! clearance) become heights above the plane, wall hexes are read from the
//! baked triangles over the plane, and the upward normal component of the
//! lighting is read from the surface raised back by the reference.
//!
//! **Below the plane.** Flattened, a visible pixel more than
//! [`FLAT_SINK_Z`] under the plane is dropped wherever it lies
//! (`below_plane_pixels`): the hex plane is the floor, and geometry under
//! it (a deck's fascia over lower ground, a wall's foot down a slope the
//! floor reference does not follow) would otherwise hang down the screen
//! over the ground beside it.
//!
//! **Floorplate.** With [`BackdropConfig::floorplate`] its walkable hexes
//! are the ground truth for floor. Flattened, over a walkable hex only a
//! floor-scene surface within `max(floor_band[0], step_height)` of the
//! plane is floor (depth 0); one higher is upright on its hex
//! (`raised_floor_pixels`) and anything visible further below the plane is
//! dropped (`sunk_pixels`): no slab or deck fragment paints depth 0 over the
//! walkable floor. (As built, heights are above each reference's own
//! ground, not the walkable surface, so only the shade applies.) In either
//! mode, after the lighting, every floor pixel (and the floor-only plane)
//! takes `foundry_render::FloorplateShade`: the contact-shadow kerb along
//! the smoothed walkable boundary and the sill frame on threshold hexes,
//! the shade the ground image takes too
//! (`map_terrain::GroundPaint::floorplate`).
//!
//! **Cut caps.** With [`BackdropConfig::cut_caps`], the upright part of
//! every reference the ceiling cut clipped is drawn with its front faces
//! and alpha tested at [`CUT_ALPHA`] (holes of a cut-out texture stay
//! open), so the opened wall shows its own faces with a straight top; back
//! faces are not drawn (on real data their light, taken with the normal
//! facing away, painted the undersides of cut roofs as white wedges over
//! the town); and every upright
//! pixel within [`CAP_BAND`] of the cut height whose upper neighbour is
//! not upright (or stands [`CAP_STEP`] lower) gets a light lip two pixels
//! deep: the cut reads as a capped wall top (`capped_references`,
//! `cap_pixels`).
//!
//! **Exit grids.** With [`BackdropConfig::exit_marks`], every floor pixel
//! (and every pixel of the floor-only plane) of an exit hex takes
//! `foundry_render::ExitStamp`'s fill, inner hex edges and patch border,
//! after the floorplate, at its integer map screen point: the stamp lies
//! exactly over the hexes, upright geometry in front still hides it
//! (`exit_pixels`).
//!
//! **Structural filter.** With [`BackdropConfig::structure`] every painted
//! reference's connected parts are classified first (the `structure`
//! module) and the overhead decks, their supports and braces are left out
//! before the split; a reference with nothing left is skipped
//! ([`crate::SkipReason::Overhead`], [`crate::SkipReason::Support`]); a
//! support standing in a hole of the walkable set (the floorplate's
//! walkable hexes, else the walkers; every hex with neither) keeps its hex
//! blocked and is painted as a stump up to `stump_height` above its floor.

use std::collections::{BTreeMap, BTreeSet};

/// How far (source units) under the flattened plane a visible pixel may
/// lie before it is dropped (module notes, "Below the plane").
pub const FLAT_SINK_Z: f32 = 48.0;

use foundry_render::{
    CellWaterMap, ExitStamp, FloorReference, FloorplateShade, Instance, Projection, Renderer,
    Scene, Shading, Surface, WaterLook, blend_water, water_view_cos,
};
use mir::GroundSampler;
use nif::StaticMesh;
use quantize::{Dither, LAST_STATIC_INDEX};

use crate::classify::Footprint;
use crate::flat;
use crate::hex::{self, Plane};
use crate::interior::{self, InteriorSlice};
use crate::render::{self, Look};
use crate::slice::{
    self, BLOCK_REACH, Inputs, LOOK_TWO_SIDED, LOOK_WIRE, Prepared, RenderKey, WireTest,
};
use crate::structure::{self, StructureClass};
use crate::{
    BackdropConfig, BackdropStatics, BackdropStats, BakedOverlay, Class, Role, SkipReason, Skipped,
    SliceError, Sliced, SlicerConfig, UnderFloor,
};

/// Cut caps: the alpha cutoff of a part the cut opened. Half: the holes
/// of a cut-out texture (a mesh fence, a torn sheet) stay open, as the
/// material draws them; a lower cutoff filled their nearly transparent
/// texels with the white those texels store, as large white shapes over
/// the town.
const CUT_ALPHA: f32 = 0.5;
/// Cut caps: an upright pixel this close (units) to the cut height is on
/// the cut edge.
const CAP_BAND: f32 = 14.0;
/// Cut caps: a pixel whose upper neighbour stands this much lower (or is
/// not upright) is on the top edge.
const CAP_STEP: f32 = 24.0;
/// Cut caps: how far the lip is lifted towards white.
const CAP_LIFT: f32 = 0.32;
/// Two depths (metres along the view) of one surface.
const SAME_SURFACE: f32 = 0.02;
/// Neighbouring depths further apart than this (metres) are not one
/// surface, for the normal estimate.
const NORMAL_BREAK: f32 = 0.25;
/// Hexes in a map.
const HEXES: usize = 40_000;
/// The identity placement of a baked (flattened) mesh.
const IDENTITY: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// A table of 40,000 hexes from a list (off-grid entries ignored).
fn mark(list: &[i32]) -> Vec<bool> {
    let mut v = vec![false; HEXES];
    for &h in list {
        if let Some(slot) = usize::try_from(h).ok().and_then(|h| v.get_mut(h)) {
            *slot = true;
        }
    }
    v
}

/// Whether reference `i` of class `class` stays an ordinary object.
fn interactive(prepared: &Prepared<'_>, i: usize, settings: &BackdropConfig) -> bool {
    let r = prepared.refs[i];
    settings.interactive.contains(&r.form.to_string())
        || r.base_kind
            .as_deref()
            .is_some_and(|k| settings.interactive_kinds.iter().any(|w| w == k))
}

/// Whether reference `i` is a placed water surface (`PWAT`) with a decoded
/// `WATR` look in `settings.water_types` (contracts 14.227).
fn water_look_of(r: &mir::Reference, settings: &BackdropConfig) -> Option<WaterLook> {
    if settings.water_types.is_empty() {
        return None;
    }
    settings.water_types.get(&r.base.to_string()).copied()
}

/// The classes the interactive run uses and which references are painted.
pub(crate) fn classes(
    prepared: &Prepared<'_>,
    settings: &BackdropConfig,
) -> (Vec<Class>, Vec<bool>) {
    let mut classes = prepared.classes.clone();
    let mut painted = vec![false; classes.len()];
    for (i, class) in classes.iter_mut().enumerate() {
        match class {
            Class::Skip(_) | Class::Sprite(Role::Door | Role::Container | Role::Item) => {}
            _ if interactive(prepared, i, settings) => {
                if !matches!(class, Class::Sprite(_)) {
                    *class = Class::Sprite(Role::Scenery);
                }
            }
            _ if water_look_of(prepared.refs[i], settings).is_some() => painted[i] = true,
            Class::GroundFlat => {}
            _ => painted[i] = true,
        }
    }
    (classes, painted)
}

/// One mesh of the painted scenes.
struct Piece {
    /// Index into the meshes the pass keeps.
    mesh: MeshAt,
    transform: [[f32; 4]; 3],
    look: Look,
    /// Screen bounds `[x0, y0, x1, y1)` with a margin.
    bounds: [i64; 4],
}

/// One placed water surface (`PWAT`) rendered in Target B (contracts 14.227).
struct WaterPiece {
    /// Mesh placed in backdrop coordinates (`BackdropStatics` pass).
    mesh: MeshAt,
    transform: [[f32; 4]; 3],
    bounds: [i64; 4],
    /// Source-space water surface height `z_water`.
    water_z: f32,
    /// Decoded `WATR` appearance.
    water_look: WaterLook,
}

#[derive(Clone, Copy)]
enum MeshAt {
    /// A prepared mesh, unchanged.
    Shared(usize),
    /// A split part the pass made.
    Owned(usize),
}

/// The split of one render key at one lift: (upright, floor) parts.
type SplitParts = (Option<MeshAt>, Option<MeshAt>, [usize; 3]);

/// Paints the references `classes` leaves painted into
/// [`Sliced::backdrop`], adding their skips and footprints to `sliced`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    inputs: &Inputs<'_>,
    renderer: &mut dyn Renderer,
    prepared: &Prepared<'_>,
    classes: &[Class],
    config: &SlicerConfig,
    settings: &BackdropConfig,
    sliced: &mut Sliced,
) -> Result<(), SliceError> {
    let projection = inputs.projection;
    let plane = inputs.plane;
    let painted = inputs.painted.unwrap_or(&[]);
    let interior = config.interior.as_ref();
    let no_land = GroundSampler::default();
    let sampler = if interior.is_some() {
        &no_land
    } else {
        inputs.sampler
    };
    let floor_z = interior.map(|i| i.floor_z);
    let textures = inputs.assets.textures();
    let decision = config.declutter.as_ref().zip(prepared.decision.as_ref());
    let walkers: BTreeSet<i32> = match decision {
        Some((profile, _)) => profile.walkers_of(config),
        None => {
            let mut w = config.open_hexes.clone();
            if let Some(l) = &config.landmark_walkers {
                w.extend(l.iter().copied());
            }
            w
        }
    };
    let mut stats = BackdropStats::default();
    let report = &mut sliced.report;
    let mut skipped: Vec<Skipped> = Vec::new();
    let mut skip = |r: &mir::Reference, class: &Class, reason: SkipReason| {
        skipped.push(Skipped {
            reference: r.form.to_string(),
            model: slice::skipped_model(r, &reason),
            reason,
        });
        (r.form.to_string(), class.kind())
    };
    let mut demoted = Vec::new();
    stats.interactive_sprites = classes
        .iter()
        .zip(&prepared.classes)
        .filter(|(now, before)| {
            matches!(now, Class::Sprite(Role::Scenery)) && !matches!(before, Class::Sprite(_))
        })
        .count();

    // The meshes, in prepared order, less their bare shapes.
    let prepared_meshes: Vec<&StaticMesh> = prepared
        .meshes
        .values()
        .filter_map(|m| m.as_ref().ok().map(|(mesh, _)| mesh))
        .collect();
    let skirts: Vec<usize> = prepared_meshes
        .iter()
        .map(|m| {
            if settings.drop_shadow_skirts {
                m.primitives
                    .iter()
                    .filter(|p| crate::is_shadow_skirt(p, textures))
                    .count()
            } else {
                0
            }
        })
        .collect();
    let left_out = |p: &nif::Primitive| {
        (settings.drop_bare_shapes && crate::is_bare_shape(p))
            || (settings.drop_shadow_skirts && crate::is_shadow_skirt(p, textures))
    };
    let cleaned: Vec<Option<StaticMesh>> = prepared_meshes
        .iter()
        .map(|m| {
            m.primitives.iter().any(left_out).then(|| StaticMesh {
                primitives: m
                    .primitives
                    .iter()
                    .filter(|p| !left_out(p))
                    .cloned()
                    .collect(),
                collision: m.collision.clone(),
                skipped_blocks: m.skipped_blocks.clone(),
            })
        })
        .collect();
    let shared: Vec<&StaticMesh> = prepared_meshes
        .iter()
        .zip(&cleaned)
        .map(|(m, c)| c.as_ref().unwrap_or(m))
        .collect();
    // The local floor's cut and the corridor clearance (module notes,
    // "Local floor").
    let corridor: Option<Vec<bool>> = settings.routes.as_ref().map(|r| {
        let mut v = vec![false; HEXES];
        for &h in &r.corridor_hexes {
            if let Some(slot) = usize::try_from(h).ok().and_then(|h| v.get_mut(h)) {
                *slot = true;
            }
        }
        v
    });
    let clearance = settings.routes.as_ref().and_then(|r| r.clearance_cut_z);
    let field = settings.floor_field.as_ref();
    let field_mode = field.is_some() || clearance.is_some();
    let max_edge = match field {
        Some(f) => 2.0 * f.cell_size,
        None => projection.tile_units(),
    };
    let on_corridor = |x: f32, y: f32| -> bool {
        let Some(c) = &corridor else {
            return false;
        };
        let st = plane.tile_of_source([f64::from(x), f64::from(y)]);
        let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
        hex::pick([f64::from(g[0]), f64::from(g[1])])
            .and_then(|h| usize::try_from(h).ok())
            .and_then(|h| c.get(h).copied())
            .unwrap_or(false)
    };
    // The arrival cutaway (module notes, "Arrival cutaway"): the corridor
    // hexes' screen centres and the pixels a storey of height lifts a point.
    let arrival = settings
        .arrival_cutaway
        .as_ref()
        .filter(|a| !a.hexes.is_empty());
    let arrival_centres: Vec<[f32; 2]> = arrival
        .map(|a| {
            a.hexes
                .iter()
                .filter_map(|h| hex::center(*h))
                .map(|c| [c[0] as f32, c[1] as f32])
                .collect()
        })
        .unwrap_or_default();
    let storey_up = projection.screen_vectors()[2];
    let storey_units = projection.storey_units();
    // The cut at a flattened point `(x, y)` (heights above the plane), or
    // infinity outside every corridor hex's columns.
    let arrival_cap = |x: f32, y: f32| -> f32 {
        let Some(a) = arrival else {
            return f32::INFINITY;
        };
        let st = plane.tile_of_source([f64::from(x), f64::from(y)]);
        let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
        // Pixels down the screen per unit of height (the lift is up).
        let per_unit = -storey_up[1] / storey_units;
        if per_unit <= 0.0 {
            return f32::INFINITY;
        }
        let mut cap = f32::INFINITY;
        for c in &arrival_centres {
            // A point at height z draws at g.y - z * per_unit (with the
            // column's slant, x moves by z * up.x / storey: small, taken at
            // the ground column).
            if (g[0] - c[0]).abs() > a.half_width_px {
                continue;
            }
            let foot = c[1] + crate::config::ARRIVAL_FIGURE_FOOT_PX;
            if g[1] < c[1] - a.figure_px {
                continue;
            }
            let enter = ((g[1] - foot) / per_unit).max(a.min_cut_z);
            cap = cap.min(enter);
        }
        cap
    };
    let shared_index: BTreeMap<&str, usize> = prepared
        .meshes
        .iter()
        .filter(|(_, m)| m.is_ok())
        .map(|(k, _)| k.as_str())
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    let mut owned: Vec<StaticMesh> = Vec::new();
    let mut splits: BTreeMap<(RenderKey, [u32; 7]), SplitParts> = BTreeMap::new();
    let mut test = WireTest {
        renderer: &mut *renderer,
        verdicts: BTreeMap::new(),
    };
    let mut floor_pieces: Vec<Piece> = Vec::new();
    let mut upright_pieces: Vec<Piece> = Vec::new();
    let mut water_pieces: Vec<WaterPiece> = Vec::new();
    let mut exterior_water_pieces: Vec<WaterPiece> = Vec::new();
    let mut wall = vec![false; HEXES];
    let mut floor_hexes: BTreeSet<i32> = BTreeSet::new();
    let anchor = [inputs.window.x_west, inputs.window.y_north, 0.0];
    let band_outdoors = [-1.0e9f32, config.floor_band[1]];
    // The ground of baked meshes: the plane.
    let flat_ground = GroundSampler::flat(0.0);
    // Flattened floorplates (the `flat` module) and the structural filter
    // (the `structure` module).
    let flat_ref: Option<&FloorReference> = settings.floor_mode.reference();
    let plate_walk: Option<Vec<bool>> = settings
        .floorplate
        .as_ref()
        .map(|p| mark(&p.walkable_hexes));
    let hex_at = |x: f64, y: f64| -> Option<i32> {
        let st = plane.tile_of_source([x, y]);
        let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
        hex::pick([f64::from(g[0]), f64::from(g[1])])
    };
    let mut candidate_of: Vec<Option<usize>> = vec![None; prepared.refs.len()];
    let mut candidates = Vec::new();
    let mut grounds: Vec<f32> = Vec::new();
    if settings.structure.is_some() || settings.pocket.is_some() {
        for (i, r) in prepared.refs.iter().enumerate() {
            if !painted.get(i).copied().unwrap_or(false) || water_look_of(r, settings).is_some() {
                continue;
            }
            let (Some(hash), Some(key)) = (r.mesh.as_ref(), RenderKey::of(r, config)) else {
                continue;
            };
            let Some(&mesh_index) = shared_index.get(hash.as_str()) else {
                continue;
            };
            let [x, y, z] = r.transform.position;
            let mut placed = key.base_matrix(config);
            placed[0][3] = x;
            placed[1][3] = y;
            placed[2][3] = z;
            candidate_of[i] = Some(candidates.len());
            candidates.push(structure::Candidate {
                model: slice::model_of(r),
                mesh: shared[mesh_index],
                placed,
            });
            grounds.push(floor_z.unwrap_or_else(|| sampler.height(x, y).unwrap_or(z)));
        }
    }
    let candidate_floor = |ci: usize, x: f64, y: f64| -> f64 {
        match flat_ref {
            Some(f) => f.height_f64(x, y),
            None => field
                .and_then(|f| f.height(x as f32, y as f32))
                .map_or(f64::from(grounds[ci]), f64::from),
        }
    };
    let verdict: Option<structure::Outcome> = settings.structure.as_ref().map(|filter| {
        let walk_table: Option<Vec<bool>> = plate_walk.clone().or_else(|| {
            (!walkers.is_empty()).then(|| mark(&walkers.iter().copied().collect::<Vec<_>>()))
        });
        let walkable = |h: i32| -> bool {
            match &walk_table {
                Some(t) => usize::try_from(h)
                    .ok()
                    .and_then(|h| t.get(h).copied())
                    .unwrap_or(false),
                None => true,
            }
        };
        structure::classify(
            &candidates,
            filter,
            &structure::Ground {
                floor: &candidate_floor,
                hex: &hex_at,
                walkable: &walkable,
            },
        )
    });
    // The pocket rule (the `structure` module, "Pockets").
    let pocket_verdict: Option<structure::PocketOutcome> = settings
        .pocket
        .as_ref()
        .map(|p| structure::pocket(&candidates, p, &candidate_floor, &hex_at));
    let keeps: Vec<Option<Vec<Vec<bool>>>> = (0..candidates.len())
        .map(|c| {
            let a = verdict.as_ref().and_then(|v| v.keep[c].as_ref());
            let b = pocket_verdict.as_ref().and_then(|v| v.keep[c].as_ref());
            match (a, b) {
                (None, None) => None,
                (Some(a), None) => Some(a.clone()),
                (None, Some(b)) => Some(b.clone()),
                (Some(a), Some(b)) => Some(
                    a.iter()
                        .zip(b)
                        .map(|(x, y)| x.iter().zip(y).map(|(p, q)| *p && *q).collect())
                        .collect(),
                ),
            }
        })
        .collect();
    let pocketed = |c: usize| -> bool {
        pocket_verdict
            .as_ref()
            .and_then(|v| v.keep[c].as_ref())
            .is_some_and(|k| k.iter().flatten().all(|keep| !keep))
    };

    for (i, r) in prepared.refs.iter().enumerate() {
        if !painted.get(i).copied().unwrap_or(false) {
            continue;
        }
        let class = &classes[i];
        let (Some(hash), Some(key)) = (r.mesh.as_ref(), RenderKey::of(r, config)) else {
            demoted.push(skip(r, class, SkipReason::NoMesh));
            continue;
        };
        let Some(&mesh_index) = shared_index.get(hash.as_str()) else {
            demoted.push(skip(r, class, SkipReason::NoMesh));
            continue;
        };
        if let Some(water_look) = water_look_of(r, settings) {
            let [x, y, z] = r.transform.position;
            if let Some(indoors) = interior
                && (z < indoors.floor_z + indoors.floor_band[0] || z >= indoors.cut_z())
            {
                continue;
            }
            let orig_mesh = prepared_meshes[mesh_index];
            let world = r.transform.matrix();
            let (backdrop_at, backdrop_transform) = match flat_ref {
                Some(reference) => {
                    let (baked, _) = flat::bake(orig_mesh, &world, reference);
                    owned.push(baked);
                    (MeshAt::Owned(owned.len() - 1), IDENTITY)
                }
                None => {
                    let ground_z = floor_z.unwrap_or_else(|| sampler.height(x, y).unwrap_or(z));
                    let mut placed = world;
                    placed[2][3] -= ground_z;
                    owned.push(orig_mesh.clone());
                    (MeshAt::Owned(owned.len() - 1), placed)
                }
            };
            if let Some(bounds) = render::screen_bounds(
                projection,
                anchor,
                mesh_at(backdrop_at, &shared, &owned),
                &backdrop_transform,
            )
            .and_then(|b| render::pixel_rect(b, 2))
            {
                water_pieces.push(WaterPiece {
                    mesh: backdrop_at,
                    transform: backdrop_transform,
                    bounds,
                    water_z: z,
                    water_look,
                });
            }
            if interior.is_none() {
                let (ext_at, ext_transform) = match flat_ref {
                    Some(_) => (backdrop_at, backdrop_transform),
                    None => {
                        let mut flat_z = world;
                        flat_z[2][3] = 0.0;
                        let scale = if config.flatten > 0.0 {
                            config.flatten
                        } else {
                            1.0
                        };
                        for v in &mut flat_z[2][..3] {
                            *v *= scale;
                        }
                        (backdrop_at, flat_z)
                    }
                };
                if let Some(bounds) = render::screen_bounds(
                    projection,
                    anchor,
                    mesh_at(ext_at, &shared, &owned),
                    &ext_transform,
                )
                .and_then(|b| render::pixel_rect(b, 2))
                {
                    exterior_water_pieces.push(WaterPiece {
                        mesh: ext_at,
                        transform: ext_transform,
                        bounds,
                        water_z: z,
                        water_look,
                    });
                }
            }
            stats.references += 1;
            continue;
        }
        let mesh = shared[mesh_index];
        let skirt_count = skirts[mesh_index];
        stats.bare_shapes += usize::from(
            settings.drop_bare_shapes
                && prepared_meshes[mesh_index]
                    .primitives
                    .iter()
                    .any(crate::is_bare_shape),
        );
        stats.shadow_skirt_references += usize::from(skirt_count > 0);
        stats.shadow_skirts += skirt_count;
        // The structural filter's verdict on this reference.
        let candidate = candidate_of[i];
        let keep_mask = candidate.and_then(|c| keeps[c].as_ref());
        let stump_mask =
            candidate.and_then(|c| verdict.as_ref().and_then(|v| v.stumps[c].as_ref()));
        let body_owned: Option<StaticMesh> =
            keep_mask.and_then(|keep| structure::filtered(mesh, keep));
        let body: Option<&StaticMesh> = match keep_mask {
            Some(_) => body_owned.as_ref(),
            None => Some(mesh),
        };
        let stump_mesh: Option<StaticMesh> =
            stump_mask.and_then(|stump| structure::filtered(mesh, stump));
        if body.is_none() && stump_mesh.is_none() {
            let reason =
                match candidate.map(|c| (pocketed(c), verdict.as_ref().map(|v| v.class[c]))) {
                    Some((true, _)) => SkipReason::FalseWayUp,
                    Some((false, Some(StructureClass::Overhead))) => SkipReason::Overhead,
                    _ => SkipReason::Support,
                };
            demoted.push(skip(r, class, reason));
            continue;
        }
        let look = slice::look_of(prepared, i, class, config, textures, projection, &mut test);
        if look & LOOK_WIRE != 0 {
            report.wire_props += 1;
            *report.wire_models.entry(slice::model_of(r)).or_insert(0) += 1;
            if config.wire.as_ref().is_some_and(|w| w.drop) {
                demoted.push(skip(r, class, SkipReason::Wire));
                continue;
            }
        }
        report.two_sided += usize::from(look & LOOK_TWO_SIDED != 0);
        let (horizontal, vertical) = slice::stretch_of(r, class, config);
        let key = key
            .with_look(look)
            .with_stretch(horizontal, vertical, config);
        let [x, y, z] = r.transform.position;
        let ground_z = floor_z.unwrap_or_else(|| sampler.height(x, y).unwrap_or(z));
        let Some((ground, _, _)) =
            slice::standing_on(projection, inputs.window, sampler, floor_z, r)
        else {
            demoted.push(skip(r, class, SkipReason::OutsideMap));
            continue;
        };
        // The cut and the floor band, relative to the cut's floor.
        let cut_floor = settings.floor_z.unwrap_or(ground_z);
        let shift = ground_z - cut_floor;
        // Every painted upright reference is cut: outdoors too a scenery
        // sprite may be a stilt, a post or a hanging deck piece over the
        // walkable ground (a town built on decks). Ground relief is low.
        let cuts = interior.is_some()
            || matches!(class, Class::Sliced | Class::Landmark | Class::Sprite(_));
        let mut cut = match interior {
            Some(indoors) => Some(
                settings
                    .ceiling_cut_z
                    .map_or(indoors.cut_height, |c| c.min(indoors.cut_height)),
            ),
            None if cuts => settings.ceiling_cut_z,
            None => None,
        };
        if let (Some(c), Some(Some(shell))) = (cut, decision.map(|(_, d)| d.cuts[i])) {
            cut = Some(c.min(shell));
        }
        // With the local floor or a corridor clearance, the cut varies over
        // the reference: measured from the field under each corner, the
        // ceiling term replaced, the constant terms (the interior's own
        // cut height, a shell cut) kept as caps.
        let surface = (field_mode && (cut.is_some() || (clearance.is_some() && cuts))).then(|| {
            let ceiling = match interior {
                Some(indoors) => settings.ceiling_cut_z.unwrap_or(indoors.cut_height),
                None => settings.ceiling_cut_z.unwrap_or(f32::INFINITY),
            };
            let mut cap = f32::INFINITY;
            if let Some(indoors) = interior {
                cap = cap.min(indoors.cut_height);
            }
            if let Some(Some(shell)) = decision.map(|(_, d)| d.cuts[i]) {
                cap = cap.min(shell);
            }
            (ceiling, cap)
        });
        let band = match interior {
            Some(indoors) => indoors.floor_band,
            None => band_outdoors,
        }
        .map(|b| b + shift);
        // Rounded to a unit, as an interior render key's lift is, so that
        // references standing alike share one split.
        let lift = (z - cut_floor).round();
        // Wire props (fences, cables, lattices): none of their lattice is
        // floor, but the ceiling cut takes them as it takes any upright
        // geometry (a fence on a deck, a cable over a street).
        let wire = look & LOOK_WIRE != 0;
        let split_band = if wire { [f32::INFINITY; 2] } else { band };
        // The split of one mesh as built: the reference's lift, its band
        // and its cut (constant, or varying with the local floor).
        let as_built = |m: &StaticMesh, top: Option<f32>, band: [f32; 2], varying: bool| {
            let slice_settings = InteriorSlice {
                floor_z: 0.0,
                cut_height: top.unwrap_or(f32::INFINITY),
                floor_band: band,
                hang_clearance: f32::INFINITY,
            };
            // Indoors, the storey below this one's floor band is not this
            // elevation's: the composer shows it, dimmed, as the lower
            // context.
            let below = match interior {
                Some(_) => band[0],
                None => f32::NEG_INFINITY,
            };
            match surface.filter(|_| varying) {
                None => (
                    interior::split_between(
                        m,
                        &key.base_matrix(config),
                        lift,
                        &slice_settings,
                        config.floor_min_up,
                        top.unwrap_or(f32::INFINITY),
                        below,
                    ),
                    0,
                ),
                Some((ceiling, cap)) => {
                    let cut_at = |p: [f32; 3]| -> [f32; 2] {
                        let (wx, wy) = (p[0] + x, p[1] + y);
                        let local = field
                            .and_then(|f| f.height(wx, wy))
                            .map_or(0.0, |h| h - cut_floor);
                        let c = cap.min(local + ceiling);
                        match clearance {
                            Some(clear) if on_corridor(wx, wy) => {
                                let c = c.min(local + clear);
                                [c, c]
                            }
                            Some(clear) => [c, c.min(local + clear)],
                            None => [c, c],
                        }
                    };
                    let s = interior::split_by_surface(
                        m,
                        &key.base_matrix(config),
                        lift,
                        &slice_settings,
                        config.floor_min_up,
                        &cut_at,
                        max_edge,
                        below,
                    );
                    let n = s.subdivided_triangles;
                    (s, n)
                }
            }
        };
        // The split of one mesh flattened (the `flat` module): baked, then
        // split with every height above the plane.
        let mut world = key.base_matrix(config);
        world[0][3] = x;
        world[1][3] = y;
        world[2][3] = z;
        let band_flat = interior.map_or(band_outdoors, |indoors| indoors.floor_band);
        let arrival_cut = arrival.is_some_and(|a| a.references.contains(&r.form.to_string()));
        let flattened = |reference: &FloorReference,
                         m: &StaticMesh,
                         top: Option<f32>,
                         band: [f32; 2],
                         corridor_rule: bool| {
            let (baked, warped) = flat::bake(m, &world, reference);
            let top = top.unwrap_or(f32::INFINITY);
            let clear = clearance.filter(|_| corridor_rule);
            let opened = corridor_rule && arrival_cut;
            let cut_at = |p: [f32; 3]| -> [f32; 2] {
                let arch = if opened {
                    arrival_cap(p[0], p[1])
                } else {
                    f32::INFINITY
                };
                let top = top.min(arch);
                match clear {
                    Some(c) if on_corridor(p[0], p[1]) => {
                        let c = top.min(c);
                        [c, c]
                    }
                    Some(c) => [top, top.min(c)],
                    None => [top, top],
                }
            };
            let slice_settings = InteriorSlice {
                floor_z: 0.0,
                cut_height: top,
                floor_band: band,
                hang_clearance: f32::INFINITY,
            };
            let below = match interior {
                Some(_) => band[0],
                None => f32::NEG_INFINITY,
            };
            let s = interior::split_by_surface(
                &baked,
                &IDENTITY,
                0.0,
                &slice_settings,
                config.floor_min_up,
                &cut_at,
                if clear.is_some() || opened {
                    projection.tile_units()
                } else {
                    f32::INFINITY
                },
                below,
            );
            let n = s.subdivided_triangles;
            (s, n, warped)
        };
        // A rigid reference (`BackdropConfig::rigid`): lowered as one piece.
        let rigid_ref = flat_ref
            .filter(|_| settings.rigid.contains(&r.form.to_string()))
            .map(|f| FloorReference::constant(f.height(x, y)));
        let flat_ref = rigid_ref.as_ref().or(flat_ref);
        let per_reference = flat_ref.is_some() || keep_mask.is_some() || stump_mesh.is_some();
        let mut stump_part: Option<MeshAt> = None;
        let parts = if per_reference {
            let mut keep = |m: Option<StaticMesh>| {
                m.map(|m| {
                    owned.push(m);
                    MeshAt::Owned(owned.len() - 1)
                })
            };
            let mut counts = [0usize; 3];
            let mut parts_of = |s: interior::Split| {
                counts[0] += s.floor_triangles;
                counts[1] += s.cut_triangles;
                counts[2] += s.ceiling_triangles;
                (s.walls, s.floor)
            };
            let (walls, floor_part) = match body {
                None => (None, None),
                Some(m) => match flat_ref {
                    Some(reference) => {
                        let (s, n, warped) = flattened(
                            reference,
                            m,
                            cut,
                            if wire { [f32::INFINITY; 2] } else { band_flat },
                            true,
                        );
                        stats.field_splits += n;
                        stats.warp_splits += warped;
                        parts_of(s)
                    }
                    None => {
                        let (s, n) = as_built(m, cut, split_band, true);
                        stats.field_splits += n;
                        parts_of(s)
                    }
                },
            };
            // A support standing in a hole of the walkable set keeps a
            // footing (the `structure` module, "Blocking").
            if let (Some(m), Some(height)) = (
                &stump_mesh,
                settings.structure.as_ref().and_then(|f| f.stump_height),
            ) {
                let walls = match flat_ref {
                    Some(reference) => {
                        flattened(reference, m, Some(height), [f32::INFINITY; 2], false)
                            .0
                            .walls
                    }
                    None => as_built(m, Some(height), [f32::INFINITY; 2], false).0.walls,
                };
                stump_part = keep(walls);
            }
            let upright = keep(walls);
            let floor = keep(floor_part);
            (upright, floor, counts)
        } else {
            // A varying cut depends on where the reference stands.
            let at = match surface {
                Some(_) => [x.to_bits(), y.to_bits(), z.to_bits()],
                None => [0; 3],
            };
            let split_key = (
                key.clone(),
                [
                    lift.to_bits(),
                    cut.unwrap_or(f32::INFINITY).to_bits(),
                    split_band[0].to_bits(),
                    split_band[1].to_bits(),
                    at[0],
                    at[1],
                    at[2],
                ],
            );
            match splits.get(&split_key) {
                Some(parts) => *parts,
                None => {
                    let (s, n) = as_built(mesh, cut, split_band, true);
                    stats.field_splits += n;
                    let counts = [s.floor_triangles, s.cut_triangles, s.ceiling_triangles];
                    let whole =
                        s.floor.is_none() && s.cut_triangles == 0 && s.ceiling_triangles == 0;
                    let mut keep = |m: Option<StaticMesh>| {
                        m.map(|m| {
                            owned.push(m);
                            MeshAt::Owned(owned.len() - 1)
                        })
                    };
                    let upright = if whole && s.walls.is_some() {
                        Some(MeshAt::Shared(mesh_index))
                    } else {
                        keep(s.walls)
                    };
                    let floor = keep(s.floor);
                    let parts = (upright, floor, counts);
                    splits.insert(split_key, parts);
                    parts
                }
            }
        };
        let (upright, floor, counts) = parts;
        stats.flattened_references += usize::from(flat_ref.is_some());
        stats.floor_triangles += counts[0];
        stats.cut_triangles += counts[1];
        stats.ceiling_triangles += counts[2];
        if upright.is_none() && floor.is_none() && stump_part.is_none() {
            let reason = if counts[1] > 0 {
                SkipReason::AboveCut
            } else {
                SkipReason::NoGeometry
            };
            demoted.push(skip(r, class, reason));
            continue;
        }
        // The scene transform: drawn (stretched) about the ground, which
        // sits at height 0 of the scene.
        let draw_z = if vertical != 1.0 {
            vertical * (z - ground_z)
        } else {
            z - ground_z
        };
        let mut transform = key.matrix(config);
        transform[0][3] = x;
        transform[1][3] = y;
        transform[2][3] = draw_z;
        if flat_ref.is_some() {
            // Baked in place, heights above the plane: only the stretch.
            transform = IDENTITY;
            transform[2][2] = vertical;
        }
        let render_look = key.look(config);
        // A clean cut (module notes, "Cut caps"): the part the cut opened
        // is drawn with its front faces, alpha tested at the usual half.
        let cut_look = if settings.cut_caps && counts[1] > 0 {
            stats.capped_references += 1;
            render::Look {
                two_sided: false,
                alpha_cutoff: Some(CUT_ALPHA),
                alpha_threshold: None,
            }
        } else {
            render_look
        };
        let mut any = false;
        for (part, is_floor) in [(upright, false), (floor, true), (stump_part, false)] {
            let look = if is_floor { render_look } else { cut_look };
            let Some(at) = part else {
                continue;
            };
            let pieces = if is_floor {
                &mut floor_pieces
            } else {
                &mut upright_pieces
            };
            let m = mesh_at(at, &shared, &owned);
            let Some(bounds) = render::screen_bounds(projection, anchor, m, &transform)
                .and_then(|b| render::pixel_rect(b, 2))
            else {
                continue;
            };
            any = true;
            pieces.push(Piece {
                mesh: at,
                transform,
                look,
                bounds,
            });
        }
        if !any {
            demoted.push(skip(r, class, SkipReason::NoGeometry));
            continue;
        }
        stats.references += 1;

        // Where it blocks: on the source geometry left after the cut (baked
        // in place and measured from the plane, when flattened).
        let mut placed = key.base_matrix(config);
        placed[0][3] = x;
        placed[1][3] = y;
        placed[2][3] = z;
        let (placed, ground_z, sampler) = match flat_ref {
            Some(_) => (IDENTITY, 0.0, &flat_ground),
            None => (placed, ground_z, sampler),
        };
        let kept: Vec<&StaticMesh> = [upright, floor]
            .into_iter()
            .flatten()
            .map(|at| mesh_at(at, &shared, &owned))
            .collect();
        // Indoors the interior tallies count the painted floor as the bake's.
        if let Some(t) = &mut report.interior {
            t.cut_triangles += counts[1];
            t.ceiling_triangles += counts[2];
            t.clipped_references += usize::from(counts[1] > 0);
            t.floor_only += usize::from(upright.is_none());
            if let Some(at) = floor {
                t.floor_references += 1;
                t.floor_triangles += counts[0];
                t.floor_area += interior::floor_cover(
                    plane,
                    mesh_at(at, &shared, &owned),
                    &placed,
                    &mut floor_hexes,
                );
            }
        }
        let mut blocks: BTreeSet<i32> = BTreeSet::new();
        let outline = |m: &StaticMesh, out: &mut BTreeSet<i32>| {
            interior::blocked_by_walls(
                plane,
                m,
                &placed,
                ground_z,
                config.step_height,
                BLOCK_REACH,
                out,
            );
        };
        let under = |m: &StaticMesh, out: &mut BTreeSet<i32>| {
            crate::overlay::blocked_under(
                plane,
                sampler,
                m,
                &placed,
                ground_z,
                config.step_height,
                out,
            );
        };
        let by_outline = interior.is_some() || counts[1] > 0;
        match class {
            Class::Sliced => {
                let mut cover = BTreeSet::new();
                for m in &kept {
                    outline(m, &mut cover);
                }
                let polygon: Vec<[f64; 2]> = slice::facts_of(prepared, i)
                    .and_then(|f| f.bounds)
                    .map(|b| Footprint::of(&r.transform, b).polygon)
                    .unwrap_or_default()
                    .iter()
                    .map(|p| plane.tile_of_source(*p))
                    .collect();
                let furniture = config.furniture.as_ref().filter(|rule| {
                    slice::furniture_of(prepared, i, class, rule, config, sampler, decision)
                        .is_some_and(slice::is_furniture)
                });
                let mut body = BTreeSet::new();
                if let Some(rule) = furniture {
                    for m in &kept {
                        crate::furniture::body_hexes(
                            plane,
                            m,
                            &placed,
                            ground_z,
                            config.step_height,
                            rule.head_height,
                            rule.reach,
                            &mut body,
                        );
                    }
                    if rule.footprints
                        && let Some(polygon) = slice::footprint_of(prepared, i)
                    {
                        sliced.footprints.insert(r.form.to_string(), polygon);
                    }
                }
                let body_blocks = furniture.is_some_and(|f| f.block_open);
                for h in cover {
                    let near = plane
                        .hex_tile(h)
                        .is_some_and(|c| slice::distance_to_polygon(&polygon, c) <= BLOCK_REACH);
                    let open =
                        config.open_hexes.contains(&h) && !(body_blocks && body.contains(&h));
                    if near && !open {
                        blocks.insert(h);
                    }
                }
                if body_blocks {
                    blocks.extend(body);
                }
            }
            Class::Landmark | Class::GroundRelief => {
                let mut cover = BTreeSet::new();
                for m in &kept {
                    if by_outline {
                        outline(m, &mut cover);
                    } else {
                        under(m, &mut cover);
                    }
                }
                // Relief outdoors blocks whatever stands under it (Target A).
                let keep_open = interior.is_some() || *class == Class::Landmark;
                blocks.extend(
                    cover
                        .into_iter()
                        .filter(|h| !(keep_open && config.open_hexes.contains(h))),
                );
            }
            Class::Sprite(role) if role.blocking() => {
                if let Some(h) = hex::pick([ground[0] as f64, ground[1] as f64]) {
                    blocks.insert(h);
                }
            }
            _ => {}
        }
        for h in blocks {
            if let Some(slot) = usize::try_from(h).ok().and_then(|h| wall.get_mut(h)) {
                *slot = true;
            }
        }
    }
    drop(test);
    if let Some(v) = &verdict {
        for &h in &v.obstacle_hexes {
            if let Some(slot) = usize::try_from(h).ok().and_then(|h| wall.get_mut(h)) {
                *slot = true;
            }
        }
        stats.structure = Some(v.stats.clone());
    }
    if let Some(v) = &pocket_verdict {
        stats.pocket = Some(v.stats.clone());
    }

    // Report the painted references that left.
    for (_, kind) in &demoted {
        report.class_mut(*kind).references -= 1;
        report.class_mut(crate::ClassKind::Skipped).references += 1;
    }
    for s in &skipped {
        *report.skips.entry(s.reason.label().to_owned()).or_insert(0) += 1;
    }
    if let Some(t) = &mut report.interior {
        t.count_skips(&report.skips);
        floor_hexes.extend(t.floor_hexes.iter().copied());
        t.floor_hexes = floor_hexes.into_iter().collect();
    }
    sliced.skipped.extend(skipped);
    sliced.skipped.sort();

    let walk: Vec<bool> = if walkers.is_empty() {
        wall.iter().map(|w| !w).collect()
    } else {
        let mut v = vec![false; HEXES];
        for &h in &walkers {
            if let Ok(h) = usize::try_from(h)
                && h < HEXES
                && !wall[h]
            {
                v[h] = true;
            }
        }
        v
    };
    let near_open: Option<Vec<bool>> = (!walkers.is_empty()).then(|| {
        let mut v = vec![false; HEXES];
        for h in crate::floor::around(&walkers, config.floor_reach) {
            if let Ok(h) = usize::try_from(h)
                && h < HEXES
            {
                v[h] = true;
            }
        }
        v
    });
    let grid = Grid::new(plane);
    let plate_rules = settings.floorplate.as_ref().map(|p| PlateRules {
        shade: FloorplateShade::new(p),
        walk: mark(&p.walkable_hexes),
        tolerance: config.floor_band[0].max(config.step_height),
    });
    let route_rules = settings
        .routes
        .as_ref()
        .filter(|r| !r.is_identity())
        .map(|r| RouteRules::new(r, plane));
    let exit_stamp = Some(ExitStamp::new(&settings.exit_marks)).filter(|e| !e.is_identity());
    let water_cos = water_view_cos(projection);
    if !exterior_water_pieces.is_empty() {
        let overlays = bake_exterior_water_overlays(
            &mut *renderer,
            anchor,
            &exterior_water_pieces,
            (&shared, &owned),
            textures,
            projection,
            plane,
            sampler,
            flat_ref,
            water_cos,
            config.render_tile,
        )?;
        sliced.overlays.extend(overlays);
    }

    // Indoors, a cell water plane at or above the storey's ceiling cut belongs
    // to an upper level or copied world template, never this storey.
    let active_cell_water = settings.cell_water.as_ref().filter(|cw| {
        !cw.is_empty()
            && match (interior, cw) {
                (Some(indoors), CellWaterMap::Interior(w)) => w.height < indoors.cut_z(),
                _ => true,
            }
    });

    let rules = Rules {
        projection,
        grid: &grid,
        wall: &wall,
        walk: &walk,
        near_open: near_open.as_deref(),
        indoors: interior.is_some(),
        ground_band: config.floor_band[0],
        fade: settings.fade,
        kerb: settings.fade_kerb_z,
        walker_box: config.walker_box.map(i64::from),
        tones: decision.map(|(profile, _)| (profile.tones.floor, profile.tones.props)),
        lighting: settings.lighting,
        under: settings.under_floor,
        route: route_rules.as_ref(),
        plane,
        flat: flat_ref,
        plate: plate_rules.as_ref(),
        exits: exit_stamp.as_ref(),
        cap: settings
            .cut_caps
            .then(|| match interior {
                Some(indoors) => Some(
                    settings
                        .ceiling_cut_z
                        .map_or(indoors.cut_height, |c| c.min(indoors.cut_height)),
                ),
                None => settings.ceiling_cut_z,
            })
            .flatten(),
        water_cos,
        floor_z,
        sampler,
        cell_water: active_cell_water,
    };
    let palette = inputs.map.capped(LAST_STATIC_INDEX)?;
    let dither = Dither::Ordered {
        strength: settings.dither_strength,
    };

    // The canvas: every piece's bounds, clipped to the map.
    let map_bounds = hex::map_screen_bounds();
    let mut rect = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for p in floor_pieces.iter().chain(&upright_pieces) {
        rect = [
            rect[0].min(p.bounds[0]),
            rect[1].min(p.bounds[1]),
            rect[2].max(p.bounds[2]),
            rect[3].max(p.bounds[3]),
        ];
    }
    if interior.is_some() {
        for p in &water_pieces {
            rect = [
                rect[0].min(p.bounds[0]),
                rect[1].min(p.bounds[1]),
                rect[2].max(p.bounds[2]),
                rect[3].max(p.bounds[3]),
            ];
        }
    }
    let rect = [
        rect[0].max(map_bounds[0]),
        rect[1].max(map_bounds[1]),
        rect[2].min(map_bounds[2]),
        rect[3].min(map_bounds[3]),
    ];
    let mut wall_hexes: Vec<i32> = (0..HEXES as i32).filter(|&h| wall[h as usize]).collect();
    wall_hexes.sort_unstable();
    if rect[0] >= rect[2] || rect[1] >= rect[3] {
        sliced.backdrop = Some(BackdropStatics {
            origin: [0, 0],
            width: 0,
            height: 0,
            colour: Vec::new(),
            depth: Vec::new(),
            fade: Vec::new(),
            wall_hexes,
            under_floor: settings.under_floor.then(UnderFloor::default),
            stats,
        });
        return Ok(());
    }
    let (cw, ch) = ((rect[2] - rect[0]) as usize, (rect[3] - rect[1]) as usize);
    let mut colour = vec![0u8; cw * ch];
    let mut depth = vec![0u16; cw * ch];
    let mut fade = vec![0u8; cw * ch];
    let mut under = if settings.under_floor {
        vec![0u8; cw * ch]
    } else {
        Vec::new()
    };
    let side = i64::from(config.render_tile.clamp(1, foundry_render::MAX_WINDOW_SIDE));
    let mut wy = rect[1];
    while wy < rect[3] {
        let wh = (rect[3] - wy).min(side);
        let mut wx = rect[0];
        while wx < rect[2] {
            let ww = (rect[2] - wx).min(side);
            // Rendered with a one pixel margin for the normal estimate.
            let outer = [wx - 1, wy - 1, wx + ww + 1, wy + wh + 1];
            let inner = [wx, wy, wx + ww, wy + wh];
            let touching = |pieces: &[Piece]| -> Vec<usize> {
                (0..pieces.len())
                    .filter(|&k| {
                        let b = pieces[k].bounds;
                        b[0] < outer[2] && b[2] > outer[0] && b[1] < outer[3] && b[3] > outer[1]
                    })
                    .collect()
            };
            let touching_water: Vec<usize> = (0..water_pieces.len())
                .filter(|&k| {
                    let b = water_pieces[k].bounds;
                    b[0] < inner[2] && b[2] > inner[0] && b[1] < inner[3] && b[3] > inner[1]
                })
                .collect();
            let (f, u) = (touching(&floor_pieces), touching(&upright_pieces));
            if !f.is_empty() || !u.is_empty() || (interior.is_some() && !touching_water.is_empty())
            {
                stats.windows += 1;
                let floor = render_layer(
                    &mut *renderer,
                    anchor,
                    &floor_pieces,
                    &f,
                    (&shared, &owned),
                    textures,
                    outer,
                    config.render_tile,
                )?;
                let upright = render_layer(
                    &mut *renderer,
                    anchor,
                    &upright_pieces,
                    &u,
                    (&shared, &owned),
                    textures,
                    outer,
                    config.render_tile,
                )?;
                let water = if touching_water.is_empty() {
                    None
                } else {
                    Some(render_water_tile(
                        &mut *renderer,
                        anchor,
                        &water_pieces,
                        &touching_water,
                        (&shared, &owned),
                        textures,
                        inner,
                        config.render_tile,
                    )?)
                };
                let window = rules.window(
                    [wx, wy, ww, wh],
                    &floor,
                    &upright,
                    water.as_ref(),
                    &mut stats,
                );
                let indexed = quantize::quantize_at(
                    &window.rgba,
                    ww as u32,
                    wh as u32,
                    &palette,
                    dither,
                    [wx as i32, wy as i32],
                )?;
                for row in 0..wh as usize {
                    let src = row * ww as usize;
                    let dst = (wy - rect[1]) as usize * cw + row * cw + (wx - rect[0]) as usize;
                    for k in 0..ww as usize {
                        if window.rgba[(src + k) * 4 + 3] == 0 {
                            continue;
                        }
                        colour[dst + k] = indexed[src + k];
                        depth[dst + k] = window.depth[src + k];
                        fade[dst + k] = window.fade[src + k];
                    }
                }
                if let Some(rgba) = &window.under {
                    let indexed = quantize::quantize_at(
                        rgba,
                        ww as u32,
                        wh as u32,
                        &palette,
                        dither,
                        [wx as i32, wy as i32],
                    )?;
                    for row in 0..wh as usize {
                        let src = row * ww as usize;
                        let dst = (wy - rect[1]) as usize * cw + row * cw + (wx - rect[0]) as usize;
                        for k in 0..ww as usize {
                            if rgba[(src + k) * 4 + 3] != 0 {
                                under[dst + k] = indexed[src + k];
                            }
                        }
                    }
                }
            }
            wx += ww;
        }
        wy += wh;
    }

    let under_floor = settings
        .under_floor
        .then(|| crop_under(&under, cw, ch, [rect[0], rect[1]]));
    // Crop to what was painted.
    let mut bbox = [usize::MAX, usize::MAX, 0, 0];
    for y in 0..ch {
        for x in 0..cw {
            if colour[y * cw + x] != 0 {
                bbox = [
                    bbox[0].min(x),
                    bbox[1].min(y),
                    bbox[2].max(x + 1),
                    bbox[3].max(y + 1),
                ];
            }
        }
    }
    let statics = if bbox[0] >= bbox[2] {
        BackdropStatics {
            origin: [0, 0],
            width: 0,
            height: 0,
            colour: Vec::new(),
            depth: Vec::new(),
            fade: Vec::new(),
            wall_hexes,
            under_floor,
            stats,
        }
    } else {
        let (bw, bh) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
        let crop = |plane: &[u8]| -> Vec<u8> {
            (bbox[1]..bbox[3])
                .flat_map(|y| plane[y * cw + bbox[0]..y * cw + bbox[2]].iter().copied())
                .collect()
        };
        let depth: Vec<u16> = (bbox[1]..bbox[3])
            .flat_map(|y| depth[y * cw + bbox[0]..y * cw + bbox[2]].iter().copied())
            .collect();
        BackdropStatics {
            origin: [
                (rect[0] + bbox[0] as i64) as i32,
                (rect[1] + bbox[1] as i64) as i32,
            ],
            width: bw as u32,
            height: bh as u32,
            colour: crop(&colour),
            depth,
            fade: crop(&fade),
            wall_hexes,
            under_floor,
            stats,
        }
    };
    sliced.backdrop = Some(statics);
    Ok(())
}

/// The floor-only canvas `cw` by `ch` at `origin` cropped to its painted
/// pixels.
fn crop_under(under: &[u8], cw: usize, ch: usize, origin: [i64; 2]) -> UnderFloor {
    let mut bbox = [usize::MAX, usize::MAX, 0, 0];
    for y in 0..ch {
        for x in 0..cw {
            if under[y * cw + x] != 0 {
                bbox = [
                    bbox[0].min(x),
                    bbox[1].min(y),
                    bbox[2].max(x + 1),
                    bbox[3].max(y + 1),
                ];
            }
        }
    }
    if bbox[0] >= bbox[2] {
        return UnderFloor::default();
    }
    UnderFloor {
        origin: [
            (origin[0] + bbox[0] as i64) as i32,
            (origin[1] + bbox[1] as i64) as i32,
        ],
        width: (bbox[2] - bbox[0]) as u32,
        height: (bbox[3] - bbox[1]) as u32,
        colour: (bbox[1]..bbox[3])
            .flat_map(|y| under[y * cw + bbox[0]..y * cw + bbox[2]].iter().copied())
            .collect(),
    }
}

/// The mesh a piece points at.
fn mesh_at<'m>(at: MeshAt, shared: &[&'m StaticMesh], owned: &'m [StaticMesh]) -> &'m StaticMesh {
    match at {
        MeshAt::Shared(k) => shared[k],
        MeshAt::Owned(k) => &owned[k],
    }
}

/// One rendered layer over `outer` (`[x0, y0, x1, y1)`): RGBA and depth.
struct Layer {
    rgba: Vec<u8>,
    depth: Vec<f32>,
}

#[allow(clippy::too_many_arguments)]
fn render_layer<'m>(
    renderer: &mut dyn Renderer,
    anchor: [f32; 3],
    pieces: &[Piece],
    chosen: &[usize],
    (shared, owned): (&[&'m StaticMesh], &'m [StaticMesh]),
    textures: &dyn foundry_render::TextureSource,
    outer: [i64; 4],
    side: u32,
) -> Result<Layer, SliceError> {
    let (w, h) = (
        (outer[2] - outer[0]) as usize,
        (outer[3] - outer[1]) as usize,
    );
    let mut layer = Layer {
        rgba: vec![0; w * h * 4],
        depth: vec![f32::INFINITY; w * h],
    };
    if chosen.is_empty() {
        return Ok(layer);
    }
    let instances: Vec<Instance<'_>> = chosen
        .iter()
        .map(|&k| {
            let p = &pieces[k];
            Instance::new(mesh_at(p.mesh, shared, owned), p.transform, textures)
                .with_two_sided(p.look.two_sided)
                .with_alpha_cutoff(p.look.alpha_cutoff)
        })
        .collect();
    let scene = Scene { anchor, instances };
    render::render_pieces(renderer, &scene, outer, side, &mut |out| {
        let ox = (i64::from(out.origin[0]) - outer[0]) as usize;
        let oy = (i64::from(out.origin[1]) - outer[1]) as usize;
        let ow = out.width as usize;
        for row in 0..out.height as usize {
            let src = row * ow;
            let dst = (oy + row) * w + ox;
            layer.rgba[dst * 4..(dst + ow) * 4].copy_from_slice(&out.rgba[src * 4..(src + ow) * 4]);
            layer.depth[dst..dst + ow].copy_from_slice(&out.depth[src..src + ow]);
        }
        Ok(())
    })?;
    Ok(layer)
}

/// Nearest placed water surface per pixel over a window `[x0, y0, x1, y1)`.
struct WaterTile {
    /// Camera depth of the nearest water surface (`f32::INFINITY` where none).
    depth: Vec<f32>,
    /// Source-space height `z_water` of that surface.
    water_z: Vec<f32>,
    /// Decoded `WATR` look of that surface (`None` where uncovered).
    look: Vec<Option<WaterLook>>,
}

#[allow(clippy::too_many_arguments)]
fn render_water_tile<'m>(
    renderer: &mut dyn Renderer,
    anchor: [f32; 3],
    pieces: &[WaterPiece],
    chosen: &[usize],
    (shared, owned): (&[&'m StaticMesh], &'m [StaticMesh]),
    textures: &dyn foundry_render::TextureSource,
    rect: [i64; 4],
    side: u32,
) -> Result<WaterTile, SliceError> {
    let (w, h) = ((rect[2] - rect[0]) as usize, (rect[3] - rect[1]) as usize);
    let mut tile = WaterTile {
        depth: vec![f32::INFINITY; w * h],
        water_z: vec![0.0; w * h],
        look: vec![None; w * h],
    };
    if chosen.is_empty() {
        return Ok(tile);
    }
    // Group by `(water_z.to_bits(), look.cache_bytes())` so distinct water
    // planes or water types preserve their exact `z_water` and `WaterLook`
    // while keeping the nearest surface per pixel without double-tinting.
    let mut groups: BTreeMap<(u32, [u8; 26]), Vec<usize>> = BTreeMap::new();
    for &k in chosen {
        let p = &pieces[k];
        groups
            .entry((p.water_z.to_bits(), p.water_look.cache_bytes()))
            .or_default()
            .push(k);
    }
    for indices in groups.values() {
        let first = &pieces[indices[0]];
        let water_z = first.water_z;
        let look = first.water_look;
        let instances: Vec<Instance<'_>> = indices
            .iter()
            .map(|&k| {
                let p = &pieces[k];
                Instance::new(mesh_at(p.mesh, shared, owned), p.transform, textures)
                    .with_shading(Shading::Unlit)
                    .with_two_sided(true)
            })
            .collect();
        let scene = Scene { anchor, instances };
        render::render_pieces(renderer, &scene, rect, side, &mut |out| {
            let ox = (i64::from(out.origin[0]) - rect[0]) as usize;
            let oy = (i64::from(out.origin[1]) - rect[1]) as usize;
            let ow = out.width as usize;
            for row in 0..out.height as usize {
                let src = row * ow;
                let dst = (oy + row) * w + ox;
                for col in 0..ow {
                    if out.rgba[(src + col) * 4 + 3] == 0 {
                        continue;
                    }
                    let d = out.depth[src + col];
                    if d < tile.depth[dst + col] {
                        tile.depth[dst + col] = d;
                        tile.water_z[dst + col] = water_z;
                        tile.look[dst + col] = Some(look);
                    }
                }
            }
            Ok(())
        })?;
    }
    Ok(tile)
}

/// Maps screen pixel centre `q` to the exterior terrain source point `(x, y)`
/// shown by `map-terrain`, matching `Flatten::land_point` when `flat_ref` is
/// active.
fn terrain_point_at(
    plane: &Plane,
    projection: &Projection,
    sampler: &GroundSampler,
    flat_ref: Option<&FloorReference>,
    q: [f64; 2],
) -> [f64; 2] {
    let mut p = plane.source_of_tile(plane.tile_of_screen(q));
    let Some(reference) = flat_ref else {
        return p;
    };
    let up = projection.screen_vectors()[2].map(f64::from);
    let storey = f64::from(projection.storey_units());
    for _ in 0..4 {
        let Some(h) = sampler.height(p[0] as f32, p[1] as f32) else {
            break;
        };
        let e = (f64::from(h) - reference.height_f64(p[0], p[1])) / storey;
        let next = plane.source_of_tile(plane.tile_of_screen([q[0] - e * up[0], q[1] - e * up[1]]));
        if !(next[0].is_finite() && next[1].is_finite()) {
            break;
        }
        let moved = ((next[0] - p[0]).powi(2) + (next[1] - p[1]).powi(2)).sqrt();
        p = next;
        if moved < 0.25 {
            break;
        }
    }
    p
}

/// Bakes exterior `PWAT` water surfaces into translucent [`BakedOverlay`]
/// tiles for `GroundImage`: painted only where the terrain lies below the
/// water plane (`z_land < z_water`), feathered at the shoreline.
#[allow(clippy::too_many_arguments)]
fn bake_exterior_water_overlays<'m>(
    renderer: &mut dyn Renderer,
    anchor: [f32; 3],
    pieces: &[WaterPiece],
    (shared, owned): (&[&'m StaticMesh], &'m [StaticMesh]),
    textures: &dyn foundry_render::TextureSource,
    projection: &Projection,
    plane: &Plane,
    sampler: &GroundSampler,
    flat_ref: Option<&FloorReference>,
    water_cos: f32,
    render_tile: u32,
) -> Result<Vec<BakedOverlay>, SliceError> {
    let map_bounds = hex::map_screen_bounds();
    let mut rect = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for p in pieces {
        rect = [
            rect[0].min(p.bounds[0]),
            rect[1].min(p.bounds[1]),
            rect[2].max(p.bounds[2]),
            rect[3].max(p.bounds[3]),
        ];
    }
    let rect = [
        rect[0].max(map_bounds[0]),
        rect[1].max(map_bounds[1]),
        rect[2].min(map_bounds[2]),
        rect[3].min(map_bounds[3]),
    ];
    if rect[0] >= rect[2] || rect[1] >= rect[3] {
        return Ok(Vec::new());
    }
    let side = i64::from(render_tile.clamp(1, foundry_render::MAX_WINDOW_SIDE));
    let mut overlays = Vec::new();
    let mut wy = rect[1];
    while wy < rect[3] {
        let wh = (rect[3] - wy).min(side);
        let mut wx = rect[0];
        while wx < rect[2] {
            let ww = (rect[2] - wx).min(side);
            let tile_rect = [wx, wy, wx + ww, wy + wh];
            let chosen: Vec<usize> = (0..pieces.len())
                .filter(|&k| {
                    let b = pieces[k].bounds;
                    b[0] < tile_rect[2]
                        && b[2] > tile_rect[0]
                        && b[1] < tile_rect[3]
                        && b[3] > tile_rect[1]
                })
                .collect();
            if !chosen.is_empty() {
                let tile = render_water_tile(
                    renderer,
                    anchor,
                    pieces,
                    &chosen,
                    (shared, owned),
                    textures,
                    tile_rect,
                    render_tile,
                )?;
                let (wu, hu) = (ww as usize, wh as usize);
                let mut rgba = vec![0u8; wu * hu * 4];
                let mut bbox = [usize::MAX, usize::MAX, 0, 0];
                for j in 0..hu {
                    for i in 0..wu {
                        let at = j * wu + i;
                        let Some(look) = tile.look[at] else {
                            continue;
                        };
                        let q = [(wx + i as i64) as f64 + 0.5, (wy + j as i64) as f64 + 0.5];
                        let src = terrain_point_at(plane, projection, sampler, flat_ref, q);
                        let water_z = tile.water_z[at];
                        let depth = match sampler.height(src[0] as f32, src[1] as f32) {
                            Some(z_land) if z_land < water_z => water_z - z_land,
                            Some(_) => continue,
                            None => 0.0,
                        };
                        let (rgb, alpha) = look.shade(depth, water_cos, depth > 0.0);
                        let a8 = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                        if a8 == 0 {
                            continue;
                        }
                        rgba[at * 4..at * 4 + 3].copy_from_slice(&rgb);
                        rgba[at * 4 + 3] = a8;
                        bbox = [
                            bbox[0].min(i),
                            bbox[1].min(j),
                            bbox[2].max(i + 1),
                            bbox[3].max(j + 1),
                        ];
                    }
                }
                if bbox[0] < bbox[2] {
                    let (cw, ch) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
                    let mut cropped = Vec::with_capacity(cw * ch * 4);
                    for j in bbox[1]..bbox[3] {
                        let start = (j * wu + bbox[0]) * 4;
                        cropped.extend_from_slice(&rgba[start..start + cw * 4]);
                    }
                    overlays.push(BakedOverlay {
                        origin: [(wx + bbox[0] as i64) as i32, (wy + bbox[1] as i64) as i32],
                        width: cw as u32,
                        height: ch as u32,
                        rgba: cropped,
                    });
                }
            }
            wx += ww;
        }
        wy += wh;
    }
    Ok(overlays)
}

/// Hex centres in tile space, and neighbours.
struct Grid {
    centres: Vec<Option<[f64; 2]>>,
}

impl Grid {
    fn new(plane: &Plane) -> Self {
        Grid {
            centres: (0..HEXES as i32).map(|h| plane.hex_tile(h)).collect(),
        }
    }

    fn centre(&self, hex: i32) -> Option<[f64; 2]> {
        usize::try_from(hex)
            .ok()
            .and_then(|h| self.centres.get(h).copied().flatten())
    }
}

/// Everything the per-pixel rules read.
struct Rules<'a> {
    projection: &'a Projection,
    grid: &'a Grid,
    wall: &'a [bool],
    walk: &'a [bool],
    near_open: Option<&'a [bool]>,
    indoors: bool,
    /// Floor-scene surfaces at most this high are floor anywhere.
    ground_band: f32,
    fade: bool,
    kerb: f32,
    walker_box: [i64; 2],
    tones: Option<(foundry_render::Tone, foundry_render::Tone)>,
    lighting: foundry_render::Lighting,
    /// Make the floor-only plane too.
    under: bool,
    route: Option<&'a RouteRules>,
    plane: &'a Plane,
    /// Flattened (the `flat` module): the floor reference, to read normals
    /// from the unflattened surface.
    flat: Option<&'a FloorReference>,
    /// The authoritative floorplate.
    plate: Option<&'a PlateRules>,
    /// Exit grids stamped into the floor.
    exits: Option<&'a ExitStamp>,
    /// Cut caps: the cut's height above the floor.
    cap: Option<f32>,
    /// Cosine of view angle to the horizontal water plane (`water_view_cos`).
    water_cos: f32,
    /// Interior storey floor Z (`None` outdoors).
    floor_z: Option<f32>,
    /// Ground height sampler (for `AsBuilt` exterior water depth).
    sampler: &'a GroundSampler,
    /// Active cell water (`CELL` `HAS_WATER` + `XCLW`/`XCWT`, contracts 14.227).
    cell_water: Option<&'a CellWaterMap>,
}

/// The floorplate's tables (module notes, "Floorplate").
struct PlateRules {
    shade: FloorplateShade,
    walk: Vec<bool>,
    /// Over a walkable hex, floor stands within this of the plane.
    tolerance: f32,
}

impl PlateRules {
    fn walkable(&self, hex: i32) -> bool {
        usize::try_from(hex)
            .ok()
            .and_then(|h| self.walk.get(h).copied())
            .unwrap_or(false)
    }
}

/// One window's result, before quantizing.
struct Window {
    /// RGBA8, alpha 255 where painted.
    rgba: Vec<u8>,
    depth: Vec<u16>,
    fade: Vec<u8>,
    /// With [`Rules::under`]: the floor-only pixels, RGBA8.
    under: Option<Vec<u8>>,
}

/// The route tone's tables (module notes, "Routes").
struct RouteRules {
    walkway: foundry_render::Walkway,
    /// Fade in front of these: the corridor proper, thresholds left out.
    fades: Vec<bool>,
}

impl RouteRules {
    fn new(tone: &crate::RouteTone, plane: &Plane) -> Self {
        let mut fades = vec![false; HEXES];
        for &h in &tone.corridor_hexes {
            if let Ok(h) = usize::try_from(h)
                && h < HEXES
            {
                fades[h] = true;
            }
        }
        RouteRules {
            walkway: foundry_render::Walkway::new(
                &tone.corridor_hexes,
                &tone.threshold_hexes,
                tone.floor_lift,
                tone.off_route_calm,
                |screen| plane.tile_of_screen(screen),
            ),
            fades,
        }
    }

    fn is(set: &[bool], hex: i32) -> bool {
        usize::try_from(hex)
            .ok()
            .and_then(|h| set.get(h).copied())
            .unwrap_or(false)
    }

    /// The walkway tone of a floor colour over ground hex `own` at tile
    /// point `st`; `None` when it changes nothing.
    fn tone(&self, rgb: [u8; 3], own: i32, st: [f32; 2]) -> Option<[u8; 3]> {
        if self.walkway.is_identity() {
            return None;
        }
        let w = self
            .walkway
            .weight(own, [f64::from(st[0]), f64::from(st[1])]);
        self.walkway.apply_rgb(rgb, w)
    }
}

/// How an upright pixel found its hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    /// The hex its surface stands over.
    Own,
    /// A wall hex beside it.
    Snapped,
}

impl Rules<'_> {
    fn is(&self, set: &[bool], hex: i32) -> bool {
        usize::try_from(hex)
            .ok()
            .and_then(|h| set.get(h).copied())
            .unwrap_or(false)
    }

    /// The hex under a tile point on the ground, clamped onto the grid.
    fn ground_hex(&self, st: [f32; 2]) -> Option<(i32, bool)> {
        let pick = |s: f32, t: f32| {
            let g = self.projection.screen([s, t, 0.0]);
            hex::pick([f64::from(g[0]), f64::from(g[1])])
        };
        if let Some(h) = pick(st[0], st[1]) {
            return Some((h, false));
        }
        let (s, t) = (st[0].clamp(0.3, 99.7), st[1].clamp(0.3, 99.7));
        pick(s, t).map(|h| (h, true))
    }

    /// The group hex of an upright surface point over ground hex `own`
    /// (module documentation, "Depth rule").
    pub(crate) fn group(&self, own: i32, st: [f32; 2]) -> (i32, Found) {
        if self.is(self.wall, own) {
            return (own, Found::Own);
        }
        let p = [f64::from(st[0]), f64::from(st[1])];
        let mut best: Option<(f64, i32)> = None;
        for n in hex::neighbours(own).into_iter().flatten() {
            if !self.is(self.wall, n) {
                continue;
            }
            let Some(c) = self.grid.centre(n) else {
                continue;
            };
            let d = (c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2);
            if best.is_none_or(|(bd, bh)| d < bd || (d == bd && n < bh)) {
                best = Some((d, n));
            }
        }
        match best {
            Some((_, n)) => (n, Found::Snapped),
            None => (own, Found::Own),
        }
    }

    /// The upward normal component at local pixel `index` of `layer`
    /// (`bw` wide), from its neighbours' depths; 0 when it cannot be read.
    fn up_at(&self, layer: &Layer, bw: usize, bh: usize, index: usize, q: [f32; 2]) -> f32 {
        let (x, y) = (index % bw, index / bw);
        let d0 = layer.depth[index];
        let tile = self.projection.tile_units();
        let storey = self.projection.storey_units();
        let point = |q: [f32; 2], d: f32| {
            let mut p = self.projection.unproject(q, d);
            if let Some(reference) = self.flat {
                // Raised back onto the surface as built.
                let src = self
                    .plane
                    .source_of_tile([f64::from(p[0]), f64::from(p[1])]);
                p[2] += (reference.height_f64(src[0], src[1]) / f64::from(storey)) as f32;
            }
            [
                f64::from(p[0]) * f64::from(tile),
                f64::from(p[1]) * f64::from(tile),
                f64::from(p[2]) * f64::from(storey),
            ]
        };
        let p0 = point(q, d0);
        let near = |k: usize| {
            let d = layer.depth[k];
            (d.is_finite() && (d - d0).abs() <= NORMAL_BREAK).then_some(d)
        };
        let step = |forward: Option<usize>, back: Option<usize>, offset: [f32; 2]| {
            if let Some(k) = forward
                && let Some(d) = near(k)
            {
                let p = point([q[0] + offset[0], q[1] + offset[1]], d);
                return Some([p[0] - p0[0], p[1] - p0[1], p[2] - p0[2]]);
            }
            if let Some(k) = back
                && let Some(d) = near(k)
            {
                let p = point([q[0] - offset[0], q[1] - offset[1]], d);
                return Some([p0[0] - p[0], p0[1] - p[1], p0[2] - p[2]]);
            }
            None
        };
        let dx = step(
            (x + 1 < bw).then_some(index + 1),
            (x > 0).then(|| index - 1),
            [1.0, 0.0],
        );
        let dy = step(
            (y + 1 < bh).then_some(index + bw),
            (y > 0).then(|| index - bw),
            [0.0, 1.0],
        );
        let (Some(a), Some(b)) = (dx, dy) else {
            return 0.0;
        };
        let mut n = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if !(length.is_finite() && length > 0.0) {
            return 0.0;
        }
        // Face the viewer.
        let v = self.projection.view_direction();
        let view = [
            f64::from(v[0]) * f64::from(tile),
            f64::from(v[1]) * f64::from(tile),
            f64::from(v[2]) * f64::from(storey),
        ];
        if n[0] * view[0] + n[1] * view[1] + n[2] * view[2] > 0.0 {
            n = n.map(|c| -c);
        }
        (n[2] / length) as f32
    }

    /// The smallest hex of `set` whose walker box holds each pixel of the
    /// window `[x, y, w, h]`, `i32::MAX` for none.
    fn cover_of(&self, set: &[bool], [x, y, w, h]: [i64; 4]) -> Vec<i32> {
        let mut out = vec![i32::MAX; (w * h) as usize];
        if !self.fade {
            return out;
        }
        let [bw, bh] = self.walker_box;
        let half = bw / 2;
        for hex in 0..HEXES as i32 {
            if !set[hex as usize] {
                continue;
            }
            let Some(c) = hex::center(hex) else {
                continue;
            };
            let (x0, x1) = ((c[0] - half).max(x), (c[0] - half + bw).min(x + w));
            let (y0, y1) = ((c[1] - bh).max(y), c[1].min(y + h));
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            for py in y0..y1 {
                let row = ((py - y) * w) as usize;
                for px in x0..x1 {
                    let slot = &mut out[row + (px - x) as usize];
                    if hex < *slot {
                        *slot = hex;
                    }
                }
            }
        }
        out
    }

    /// Whether a floor-scene surface over ground hex `own` at `height` is
    /// floor (depth 0).
    fn floor_here(&self, own: i32, height: f32) -> bool {
        self.indoors
            || height <= self.ground_band
            || (!self.is(self.wall, own) && self.near_open.is_none_or(|v| self.is(v, own)))
    }

    /// A floor pixel's colour before lighting: the floor tone, then the
    /// route tone. Counts a route-toned pixel in `toned`.
    fn floor_rgb(&self, rgb: [u8; 3], own: i32, st: [f32; 2], toned: &mut u64) -> [u8; 3] {
        let rgb = match self.tones {
            Some((floor_tone, _)) => floor_tone.apply_rgb(rgb),
            None => rgb,
        };
        match self.route {
            Some(route) => match route.tone(rgb, own, st) {
                Some(out) => {
                    *toned += 1;
                    out
                }
                None => rgb,
            },
            None => rgb,
        }
    }

    /// World source Z of a surface point at tile `(s, t)` and scene `height`.
    fn world_z(&self, st: [f32; 2], height: f32) -> f32 {
        if let Some(reference) = self.flat {
            let src = self
                .plane
                .source_of_tile([f64::from(st[0]), f64::from(st[1])]);
            reference.height(src[0] as f32, src[1] as f32) + height
        } else if let Some(fz) = self.floor_z {
            fz + height
        } else {
            let src = self
                .plane
                .source_of_tile([f64::from(st[0]), f64::from(st[1])]);
            self.sampler
                .height(src[0] as f32, src[1] as f32)
                .unwrap_or(0.0)
                + height
        }
    }

    /// Decides every pixel of the window `[x, y, w, h]` from the two layers
    /// rendered over it with a one pixel margin.
    fn window(
        &self,
        [x, y, w, h]: [i64; 4],
        floor: &Layer,
        upright: &Layer,
        water: Option<&WaterTile>,
        stats: &mut BackdropStats,
    ) -> Window {
        let (bw, bh) = ((w + 2) as usize, (h + 2) as usize);
        let n = (w * h) as usize;
        let mut out = Window {
            rgba: vec![0; n * 4],
            depth: vec![0; n],
            fade: vec![0; n],
            under: self.under.then(|| vec![0; n * 4]),
        };
        let mut surfaces = vec![Surface::WALL; n];
        let mut heights = vec![f32::NAN; n];
        let track_water = water.is_some() || self.cell_water.is_some();
        let track_cell_xy = self.cell_water.is_some();
        let mut surf_z = if track_water {
            vec![f32::NAN; n]
        } else {
            Vec::new()
        };
        let mut surf_d = if track_water {
            vec![f32::INFINITY; n]
        } else {
            Vec::new()
        };
        let mut surf_xy = if track_cell_xy {
            vec![[0.0f32; 2]; n]
        } else {
            Vec::new()
        };
        let mut under_z = if track_water && self.under {
            vec![f32::NAN; n]
        } else {
            Vec::new()
        };
        let mut under_xy = if track_cell_xy && self.under {
            vec![[0.0f32; 2]; n]
        } else {
            Vec::new()
        };
        let cover = self.cover_of(self.walk, [x, y, w, h]);
        let corridor_cover = self
            .route
            .filter(|r| r.fades.iter().any(|f| *f))
            .map(|r| self.cover_of(&r.fades, [x, y, w, h]));
        let storey = self.projection.storey_units();
        let mut toned = 0u64;
        for j in 0..h as usize {
            for i in 0..w as usize {
                let local = (j + 1) * bw + i + 1;
                let at = j * w as usize + i;
                let (df, du) = (floor.depth[local], upright.depth[local]);
                let f_on = floor.rgba[local * 4 + 3] != 0;
                let u_on = upright.rgba[local * 4 + 3] != 0;
                let q = [(x + i as i64) as f32 + 0.5, (y + j as i64) as f32 + 0.5];
                // The floor-only plane: the floor scene's own pixel, when
                // it is floor, coloured as the visible floor would be.
                let mut under_floor: Option<[u8; 3]> = None;
                if f_on && let Some(buffer) = &mut out.under {
                    let ste = self.projection.unproject(q, df);
                    if let Some((own, _)) = self.ground_hex([ste[0], ste[1]])
                        && self.floor_here(own, ste[2] * storey)
                        && self
                            .plate
                            .filter(|_| self.flat.is_some())
                            .is_none_or(|plate| {
                                !plate.walkable(own) || (ste[2] * storey).abs() <= plate.tolerance
                            })
                    {
                        let rgb = [0, 1, 2].map(|k| floor.rgba[local * 4 + k]);
                        let mut quiet = 0;
                        let rgb = self.floor_rgb(rgb, own, [ste[0], ste[1]], &mut quiet);
                        buffer[at * 4..at * 4 + 3].copy_from_slice(&rgb);
                        buffer[at * 4 + 3] = 255;
                        if track_water {
                            under_z[at] = self.world_z([ste[0], ste[1]], ste[2] * storey);
                            if track_cell_xy {
                                let src = self
                                    .plane
                                    .source_of_tile([f64::from(ste[0]), f64::from(ste[1])]);
                                under_xy[at] = [src[0] as f32, src[1] as f32];
                            }
                        }
                        under_floor = Some(rgb);
                    }
                }
                let use_floor = match (f_on, u_on) {
                    (false, false) => continue,
                    (true, false) => true,
                    (false, true) => false,
                    (true, true) => df <= du + SAME_SURFACE,
                };
                let (layer, d) = if use_floor {
                    (floor, df)
                } else {
                    (upright, du)
                };
                let ste = self.projection.unproject(q, d);
                let height = ste[2] * storey;
                let Some((own, clamped)) = self.ground_hex([ste[0], ste[1]]) else {
                    stats.dropped_pixels += 1;
                    continue;
                };
                let mut is_floor = use_floor && self.floor_here(own, height);
                // Flattened, the floorplate is the ground truth over
                // walkable hexes: only the floor itself (within the
                // tolerance of the plane) paints depth 0 there; anything
                // sunk under the plane is dropped, a slab above it stands
                // upright on its hex. (As built, heights are above each
                // reference's own ground, which is not the walkable
                // surface: only the kerbs apply.)
                // Flattened, nothing paints below the plane anywhere: a
                // deck's fascia, a wall's foot or a stilt reaching down to
                // ground the floor reference lies above would hang down
                // the screen as a dark curtain over the ground (the ground
                // image shows the land there instead).
                if self.flat.is_some()
                    && height < -FLAT_SINK_Z
                    && !self.plate.is_some_and(|plate| plate.walkable(own))
                {
                    stats.below_plane_pixels += 1;
                    continue;
                }
                if let Some(plate) = self.plate
                    && self.flat.is_some()
                    && plate.walkable(own)
                {
                    if height < -plate.tolerance {
                        stats.sunk_pixels += 1;
                        continue;
                    }
                    if is_floor && height > plate.tolerance {
                        stats.raised_floor_pixels += 1;
                        is_floor = false;
                    }
                }
                let rgb = [0, 1, 2].map(|k| layer.rgba[local * 4 + k]);
                let rgb = if is_floor {
                    match under_floor {
                        // The same pixel, already coloured.
                        Some(rgb) => {
                            toned += u64::from(
                                self.route
                                    .is_some_and(|r| r.tone(rgb, own, [ste[0], ste[1]]).is_some()),
                            );
                            rgb
                        }
                        None => self.floor_rgb(rgb, own, [ste[0], ste[1]], &mut toned),
                    }
                } else {
                    match self.tones {
                        Some((_, props)) => props.apply_rgb(rgb),
                        None => rgb,
                    }
                };
                out.rgba[at * 4..at * 4 + 3].copy_from_slice(&rgb);
                out.rgba[at * 4 + 3] = 255;
                if track_water {
                    surf_z[at] = self.world_z([ste[0], ste[1]], height);
                    surf_d[at] = d;
                    if track_cell_xy {
                        let src = self
                            .plane
                            .source_of_tile([f64::from(ste[0]), f64::from(ste[1])]);
                        surf_xy[at] = [src[0] as f32, src[1] as f32];
                    }
                }
                if is_floor {
                    stats.floor_pixels += 1;
                    surfaces[at] = Surface::FLOOR;
                    continue;
                }
                stats.upright_pixels += 1;
                let (group, found) = self.group(own, [ste[0], ste[1]]);
                if clamped {
                    stats.clamped_pixels += 1;
                } else if found == Found::Snapped {
                    stats.snapped_pixels += 1;
                }
                out.depth[at] = (group + 1) as u16;
                heights[at] = height;
                surfaces[at] = if use_floor {
                    Surface::structure(1.0)
                } else {
                    Surface::structure(self.up_at(upright, bw, bh, local, q))
                };
                if self.fade {
                    let picked = hex::pick([f64::from(q[0]), f64::from(q[1])]);
                    if height > self.kerb {
                        let over = picked.is_some_and(|g| self.is(self.walk, g));
                        if over || cover[at] < group {
                            out.fade[at] = 1;
                            stats.faded_pixels += 1;
                        }
                    }
                    // In front of a corridor (on the camera's side of it):
                    // always faded, whatever its height.
                    if out.fade[at] == 0
                        && let (Some(route), Some(corridor_cover)) = (self.route, &corridor_cover)
                    {
                        let over =
                            picked.is_some_and(|g| g <= group && RouteRules::is(&route.fades, g));
                        if over || corridor_cover[at] <= group {
                            out.fade[at] = 1;
                            stats.faded_pixels += 1;
                            stats.corridor_faded_pixels += 1;
                        }
                    }
                }
            }
        }
        stats.route_toned_pixels += toned;
        self.lighting.apply_with(&mut out.rgba, |k| surfaces[k]);
        // Cut caps: a light lip along the top edge of every upright surface
        // ending at the cut, two pixels deep.
        if let Some(cut) = self.cap {
            let wu = w as usize;
            let mut lip = vec![false; n];
            for j in 0..h as usize {
                for i in 0..wu {
                    let at = j * wu + i;
                    let here = heights[at];
                    if !(here.is_finite() && (here - cut).abs() <= CAP_BAND) {
                        continue;
                    }
                    let above = if j > 0 { heights[at - wu] } else { f32::NAN };
                    if !above.is_finite() || above < here - CAP_STEP {
                        lip[at] = true;
                        if j + 1 < h as usize && heights[at + wu].is_finite() {
                            lip[at + wu] = true;
                        }
                    }
                }
            }
            for (k, l) in lip.iter().enumerate() {
                if *l && out.rgba[k * 4 + 3] != 0 {
                    for c in 0..3 {
                        let v = f32::from(out.rgba[k * 4 + c]);
                        out.rgba[k * 4 + c] = (v + (255.0 - v) * CAP_LIFT).round() as u8;
                    }
                    stats.cap_pixels += 1;
                }
            }
        }
        if let Some(buffer) = &mut out.under {
            self.lighting.apply(buffer, Surface::FLOOR);
        }
        // The kerbs and threshold frames, on floor pixels only, after the
        // lighting (laid like the other floor cues).
        if let Some(plate) = self.plate {
            for j in 0..h as usize {
                for i in 0..w as usize {
                    let at = j * w as usize + i;
                    let q = [(x + i as i64) as f64 + 0.5, (y + j as i64) as f64 + 0.5];
                    if out.rgba[at * 4 + 3] != 0 && surfaces[at].floor {
                        let rgb = [0, 1, 2].map(|k| out.rgba[at * 4 + k]);
                        if let Some(c) = plate.shade.apply_rgb(rgb, q) {
                            out.rgba[at * 4..at * 4 + 3].copy_from_slice(&c);
                            stats.kerb_pixels += 1;
                        }
                    }
                    if let Some(buffer) = &mut out.under
                        && buffer[at * 4 + 3] != 0
                    {
                        let rgb = [0, 1, 2].map(|k| buffer[at * 4 + k]);
                        if let Some(c) = plate.shade.apply_rgb(rgb, q) {
                            buffer[at * 4..at * 4 + 3].copy_from_slice(&c);
                        }
                    }
                }
            }
        }
        // Placed water surfaces (`PWAT`, contracts 14.227): tint submerged
        // painted pixels in their `WATR` colour while leaving dry geometry
        // above the water plane untouched and keeping open water at depth 0 so
        // actors standing in it remain visible.
        let mut pwat_hit = if self.cell_water.is_some() && water.is_some() {
            vec![false; n]
        } else {
            Vec::new()
        };
        let mut pwat_under_hit = if self.cell_water.is_some() && water.is_some() && self.under {
            vec![false; n]
        } else {
            Vec::new()
        };
        if let Some(tile) = water {
            let tol = if self.indoors { 0.5 } else { 0.0 };
            for at in 0..n {
                let Some(look) = tile.look[at] else {
                    continue;
                };
                let water_z = tile.water_z[at];
                let dw = tile.depth[at];
                if out.rgba[at * 4 + 3] != 0 {
                    let wz = surf_z[at];
                    if wz.is_finite() && dw <= surf_d[at] + SAME_SURFACE && wz < water_z + tol {
                        let (w_rgb, alpha) =
                            look.shade((water_z - wz).max(0.0), self.water_cos, false);
                        let dst = [out.rgba[at * 4], out.rgba[at * 4 + 1], out.rgba[at * 4 + 2]];
                        let blended = blend_water(dst, w_rgb, alpha);
                        out.rgba[at * 4..at * 4 + 3].copy_from_slice(&blended);
                        if let Some(slot) = pwat_hit.get_mut(at) {
                            *slot = true;
                        }
                    }
                } else if self.indoors {
                    let (w_rgb, alpha) = look.shade(look.fog_far, self.water_cos, false);
                    let blended = blend_water([0, 0, 0], w_rgb, alpha);
                    out.rgba[at * 4..at * 4 + 3].copy_from_slice(&blended);
                    out.rgba[at * 4 + 3] = 255;
                    out.depth[at] = 0;
                    out.fade[at] = 0;
                    surfaces[at] = Surface::FLOOR;
                    if let Some(slot) = pwat_hit.get_mut(at) {
                        *slot = true;
                    }
                }
                if let Some(buffer) = &mut out.under
                    && buffer[at * 4 + 3] != 0
                {
                    let wz = under_z[at];
                    if wz.is_finite() && wz < water_z + tol {
                        let (w_rgb, alpha) =
                            look.shade((water_z - wz).max(0.0), self.water_cos, false);
                        let dst = [buffer[at * 4], buffer[at * 4 + 1], buffer[at * 4 + 2]];
                        let blended = blend_water(dst, w_rgb, alpha);
                        buffer[at * 4..at * 4 + 3].copy_from_slice(&blended);
                        if let Some(slot) = pwat_under_hit.get_mut(at) {
                            *slot = true;
                        }
                    }
                }
            }
        }
        // Cell water (`CELL` `HAS_WATER` + `XCLW`/`XCWT`, contracts 14.227):
        // tint painted static pixels strictly below the cell's water plane;
        // empty void outside walls and dry surfaces at or above `cw.height`
        // are never painted.
        if let Some(cw_map) = self.cell_water {
            for at in 0..n {
                if !pwat_hit.get(at).copied().unwrap_or(false) && out.rgba[at * 4 + 3] != 0 {
                    let wz = surf_z[at];
                    if wz.is_finite()
                        && let Some(cw) = cw_map.at(surf_xy[at][0], surf_xy[at][1])
                        && wz < cw.height
                    {
                        let (w_rgb, alpha) = cw.look.shade(cw.height - wz, self.water_cos, false);
                        let dst = [out.rgba[at * 4], out.rgba[at * 4 + 1], out.rgba[at * 4 + 2]];
                        let blended = blend_water(dst, w_rgb, alpha);
                        out.rgba[at * 4..at * 4 + 3].copy_from_slice(&blended);
                    }
                }
                if let Some(buffer) = &mut out.under
                    && !pwat_under_hit.get(at).copied().unwrap_or(false)
                    && buffer[at * 4 + 3] != 0
                {
                    let wz = under_z[at];
                    if wz.is_finite()
                        && let Some(cw) = cw_map.at(under_xy[at][0], under_xy[at][1])
                        && wz < cw.height
                    {
                        let (w_rgb, alpha) = cw.look.shade(cw.height - wz, self.water_cos, false);
                        let dst = [buffer[at * 4], buffer[at * 4 + 1], buffer[at * 4 + 2]];
                        let blended = blend_water(dst, w_rgb, alpha);
                        buffer[at * 4..at * 4 + 3].copy_from_slice(&blended);
                    }
                }
            }
        }
        // Exit grids, last: no kerb or threshold frame paints over them.
        if let Some(stamp) = self.exits {
            for j in 0..h as usize {
                for i in 0..w as usize {
                    let at = j * w as usize + i;
                    let point = [(x + i as i64) as i32, (y + j as i64) as i32];
                    if out.rgba[at * 4 + 3] != 0 && surfaces[at].floor {
                        let rgb = [0, 1, 2].map(|k| out.rgba[at * 4 + k]);
                        if let Some(c) = stamp.apply_rgb(rgb, point) {
                            out.rgba[at * 4..at * 4 + 3].copy_from_slice(&c);
                            stats.exit_pixels += 1;
                        }
                    }
                    if let Some(buffer) = &mut out.under
                        && buffer[at * 4 + 3] != 0
                    {
                        let rgb = [0, 1, 2].map(|k| buffer[at * 4 + k]);
                        if let Some(c) = stamp.apply_rgb(rgb, point) {
                            buffer[at * 4..at * 4 + 3].copy_from_slice(&c);
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod rules {
    //! The per-pixel rules on their own, for tests.
    pub(crate) use super::Found;

    /// The group hex of an upright surface at tile point `st`, with `walls`
    /// the wall hexes (module documentation, "Depth rule").
    pub(crate) fn group_of(walls: &[i32], st: [f32; 2]) -> Option<(i32, Found)> {
        let projection = crate::tests::projection();
        let plane = crate::hex::Plane::new(&projection, 0.0, 0.0)?;
        let mut wall = vec![false; super::HEXES];
        for &h in walls {
            wall[h as usize] = true;
        }
        let walk = vec![false; super::HEXES];
        let grid = super::Grid::new(&plane);
        let no_land = mir::GroundSampler::default();
        let rules = super::Rules {
            projection: &projection,
            grid: &grid,
            wall: &wall,
            walk: &walk,
            near_open: None,
            indoors: false,
            ground_band: 8.0,
            fade: false,
            kerb: 60.0,
            walker_box: [48, 80],
            tones: None,
            lighting: foundry_render::Lighting::IDENTITY,
            under: false,
            route: None,
            plane: &plane,
            flat: None,
            plate: None,
            exits: None,
            cap: None,
            water_cos: 0.5,
            floor_z: None,
            sampler: &no_land,
            cell_water: None,
        };
        let (own, _) = rules.ground_hex(st)?;
        Some(rules.group(own, st))
    }
}
