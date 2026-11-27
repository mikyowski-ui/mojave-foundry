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
//! then [`BackdropConfig::lighting`] with each pixel's surface (floor
//! pixels face up and are walkable; an upright pixel's upward normal
//! component is read from its neighbours' depths), then the palette map
//! with every index above 228 reserved and ordered dither at absolute map
//! screen coordinates. A painted pixel is never index 0.

use std::collections::{BTreeMap, BTreeSet};

use foundry_render::{Instance, Projection, Renderer, Scene, Surface};
use mir::GroundSampler;
use nif::StaticMesh;
use quantize::{Dither, LAST_STATIC_INDEX};

use crate::classify::Footprint;
use crate::hex::{self, Plane};
use crate::interior::{self, InteriorSlice};
use crate::render::{self, Look};
use crate::slice::{
    self, BLOCK_REACH, Inputs, LOOK_TWO_SIDED, LOOK_WIRE, Prepared, RenderKey, WireTest,
};
use crate::{
    BackdropConfig, BackdropStatics, BackdropStats, Class, Role, SkipReason, Skipped, SliceError,
    Sliced, SlicerConfig,
};

/// Two depths (metres along the view) of one surface.
const SAME_SURFACE: f32 = 0.02;
/// Neighbouring depths further apart than this (metres) are not one
/// surface, for the normal estimate.
const NORMAL_BREAK: f32 = 0.25;
/// Hexes in a map.
const HEXES: usize = 40_000;

/// Whether reference `i` of class `class` stays an ordinary object.
fn interactive(prepared: &Prepared<'_>, i: usize, settings: &BackdropConfig) -> bool {
    let r = prepared.refs[i];
    settings.interactive.contains(&r.form.to_string())
        || r.base_kind
            .as_deref()
            .is_some_and(|k| settings.interactive_kinds.iter().any(|w| w == k))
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

    // The meshes, in prepared order.
    let shared: Vec<&StaticMesh> = prepared
        .meshes
        .values()
        .filter_map(|m| m.as_ref().ok().map(|(mesh, _)| mesh))
        .collect();
    let shared_index: BTreeMap<&str, usize> = prepared
        .meshes
        .iter()
        .filter(|(_, m)| m.is_ok())
        .map(|(k, _)| k.as_str())
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    let mut owned: Vec<StaticMesh> = Vec::new();
    let mut splits: BTreeMap<(RenderKey, [u32; 4]), SplitParts> = BTreeMap::new();
    let mut test = WireTest {
        renderer: &mut *renderer,
        verdicts: BTreeMap::new(),
    };
    let mut floor_pieces: Vec<Piece> = Vec::new();
    let mut upright_pieces: Vec<Piece> = Vec::new();
    let mut wall = vec![false; HEXES];
    let mut floor_hexes: BTreeSet<i32> = BTreeSet::new();
    let anchor = [inputs.window.x_west, inputs.window.y_north, 0.0];
    let band_outdoors = [-1.0e9f32, config.floor_band[1]];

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
        let mesh = shared[mesh_index];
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
        let band = match interior {
            Some(indoors) => indoors.floor_band,
            None => band_outdoors,
        }
        .map(|b| b + shift);
        // Rounded to a unit, as an interior render key's lift is, so that
        // references standing alike share one split.
        let lift = (z - cut_floor).round();
        let parts = if look & LOOK_WIRE != 0 {
            // Wire props are drawn whole: none of their lattice is floor.
            (Some(MeshAt::Shared(mesh_index)), None, [0; 3])
        } else {
            let split_key = (
                key.clone(),
                [
                    lift.to_bits(),
                    cut.unwrap_or(f32::INFINITY).to_bits(),
                    band[0].to_bits(),
                    band[1].to_bits(),
                ],
            );
            match splits.get(&split_key) {
                Some(parts) => *parts,
                None => {
                    let slice_settings = InteriorSlice {
                        floor_z: 0.0,
                        cut_height: cut.unwrap_or(f32::INFINITY),
                        floor_band: band,
                        hang_clearance: f32::INFINITY,
                    };
                    // Indoors, the storey below this one's floor band is
                    // not this elevation's: the composer shows it, dimmed,
                    // as the lower context.
                    let below = match interior {
                        Some(_) => band[0],
                        None => f32::NEG_INFINITY,
                    };
                    let s = interior::split_between(
                        mesh,
                        &key.base_matrix(config),
                        lift,
                        &slice_settings,
                        config.floor_min_up,
                        cut.unwrap_or(f32::INFINITY),
                        below,
                    );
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
        stats.floor_triangles += counts[0];
        stats.cut_triangles += counts[1];
        stats.ceiling_triangles += counts[2];
        if upright.is_none() && floor.is_none() {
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
        let render_look = key.look(config);
        let mut any = false;
        for (part, pieces) in [(upright, &mut upright_pieces), (floor, &mut floor_pieces)] {
            let Some(at) = part else {
                continue;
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
                look: render_look,
                bounds,
            });
        }
        if !any {
            demoted.push(skip(r, class, SkipReason::NoGeometry));
            continue;
        }
        stats.references += 1;

        // Where it blocks: on the source geometry left after the cut.
        let mut placed = key.base_matrix(config);
        placed[0][3] = x;
        placed[1][3] = y;
        placed[2][3] = z;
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
            stats,
        });
        return Ok(());
    }
    let (cw, ch) = ((rect[2] - rect[0]) as usize, (rect[3] - rect[1]) as usize);
    let mut colour = vec![0u8; cw * ch];
    let mut depth = vec![0u16; cw * ch];
    let mut fade = vec![0u8; cw * ch];
    let side = i64::from(config.render_tile.clamp(1, foundry_render::MAX_WINDOW_SIDE));
    let mut wy = rect[1];
    while wy < rect[3] {
        let wh = (rect[3] - wy).min(side);
        let mut wx = rect[0];
        while wx < rect[2] {
            let ww = (rect[2] - wx).min(side);
            // Rendered with a one pixel margin for the normal estimate.
            let outer = [wx - 1, wy - 1, wx + ww + 1, wy + wh + 1];
            let touching = |pieces: &[Piece]| -> Vec<usize> {
                (0..pieces.len())
                    .filter(|&k| {
                        let b = pieces[k].bounds;
                        b[0] < outer[2] && b[2] > outer[0] && b[1] < outer[3] && b[3] > outer[1]
                    })
                    .collect()
            };
            let (f, u) = (touching(&floor_pieces), touching(&upright_pieces));
            if !f.is_empty() || !u.is_empty() {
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
                let window = rules.window([wx, wy, ww, wh], &floor, &upright, &mut stats);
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
            }
            wx += ww;
        }
        wy += wh;
    }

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
            stats,
        }
    };
    sliced.backdrop = Some(statics);
    Ok(())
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
}

/// One window's result, before quantizing.
struct Window {
    /// RGBA8, alpha 255 where painted.
    rgba: Vec<u8>,
    depth: Vec<u16>,
    fade: Vec<u8>,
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
            let p = self.projection.unproject(q, d);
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

    /// The smallest walkable hex whose walker box holds each pixel of the
    /// window `[x, y, w, h]`, `i32::MAX` for none.
    fn walker_cover(&self, [x, y, w, h]: [i64; 4]) -> Vec<i32> {
        let mut out = vec![i32::MAX; (w * h) as usize];
        if !self.fade {
            return out;
        }
        let [bw, bh] = self.walker_box;
        let half = bw / 2;
        for hex in 0..HEXES as i32 {
            if !self.walk[hex as usize] {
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

    /// Decides every pixel of the window `[x, y, w, h]` from the two layers
    /// rendered over it with a one pixel margin.
    fn window(
        &self,
        [x, y, w, h]: [i64; 4],
        floor: &Layer,
        upright: &Layer,
        stats: &mut BackdropStats,
    ) -> Window {
        let (bw, bh) = ((w + 2) as usize, (h + 2) as usize);
        let n = (w * h) as usize;
        let mut out = Window {
            rgba: vec![0; n * 4],
            depth: vec![0; n],
            fade: vec![0; n],
        };
        let mut surfaces = vec![Surface::WALL; n];
        let cover = self.walker_cover([x, y, w, h]);
        let storey = self.projection.storey_units();
        for j in 0..h as usize {
            for i in 0..w as usize {
                let local = (j + 1) * bw + i + 1;
                let at = j * w as usize + i;
                let (df, du) = (floor.depth[local], upright.depth[local]);
                let f_on = floor.rgba[local * 4 + 3] != 0;
                let u_on = upright.rgba[local * 4 + 3] != 0;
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
                let q = [(x + i as i64) as f32 + 0.5, (y + j as i64) as f32 + 0.5];
                let ste = self.projection.unproject(q, d);
                let height = ste[2] * storey;
                let Some((own, clamped)) = self.ground_hex([ste[0], ste[1]]) else {
                    stats.dropped_pixels += 1;
                    continue;
                };
                let is_floor = use_floor
                    && (self.indoors
                        || height <= self.ground_band
                        || (!self.is(self.wall, own)
                            && self.near_open.is_none_or(|v| self.is(v, own))));
                let rgb = [0, 1, 2].map(|k| layer.rgba[local * 4 + k]);
                let rgb = match self.tones {
                    Some((floor_tone, _)) if is_floor => floor_tone.apply_rgb(rgb),
                    Some((_, props)) => props.apply_rgb(rgb),
                    None => rgb,
                };
                out.rgba[at * 4..at * 4 + 3].copy_from_slice(&rgb);
                out.rgba[at * 4 + 3] = 255;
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
                surfaces[at] = if use_floor {
                    Surface::structure(1.0)
                } else {
                    Surface::structure(self.up_at(upright, bw, bh, local, q))
                };
                if self.fade && height > self.kerb {
                    let over = hex::pick([f64::from(q[0]), f64::from(q[1])])
                        .is_some_and(|g| self.is(self.walk, g));
                    if over || cover[at] < group {
                        out.fade[at] = 1;
                        stats.faded_pixels += 1;
                    }
                }
            }
        }
        self.lighting.apply_with(&mut out.rgba, |k| surfaces[k]);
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
        };
        let (own, _) = rules.ground_hex(st)?;
        Some(rules.group(own, st))
    }
}
