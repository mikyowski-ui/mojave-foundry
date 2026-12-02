//! Target B in the map stage (`docs/contracts.md` section 12): the glue
//! between the options of [`crate::target_b`] and the crates that paint,
//! build and write a backdrop. Nothing here runs for a map whose target is
//! `tiles`.
//!
//! - [`slicer_config`]: the slicer's [`map_slicer::BackdropConfig`] of one
//!   elevation from the effective `[backdrop]` table, the builder's
//!   interactive set and the storey floor.
//! - [`statics_planes`], [`ground_planes`]: the slicer's painted statics and
//!   the terrain's ground image as the composer's [`backdrop::Planes`].
//! - [`keep_context`]: a district keeps only the pixels over its context
//!   hexes (contracts 12.3).
//! - [`compose`]: every painted elevation of one map, lowest first, each
//!   finished elevation handed to the next as its lower context, written
//!   into the layer; the finished planes come back for the previews.
//! - [`preview`]: the map as the engine draws it (floor pixels, then per
//!   hex the objects of that hex and the upright pixels standing on it).

use std::collections::BTreeSet;

use vault_formats::geometry::HexGrid;

use crate::config::ConvertError;
use crate::target_b::Backdrop;

fn stage(error: impl std::fmt::Display) -> ConvertError {
    ConvertError::Stage {
        stage: "map",
        reason: error.to_string(),
    }
}

/// The slicer's painting options for one elevation. `interactive` stays
/// objects (the builder's interactive and hidden sets); `floor_z` is the
/// storey or level floor the ceiling cut is measured from (`None`: each
/// reference's own ground).
pub(crate) fn slicer_config(
    settings: &Backdrop,
    interactive: BTreeSet<String>,
    floor_z: Option<f32>,
) -> map_slicer::BackdropConfig {
    map_slicer::BackdropConfig {
        ceiling_cut_z: settings.ceiling_cut_z.map(|z| z as f32),
        fade: settings.fade,
        fade_kerb_z: settings.fade_kerb_z as f32,
        lighting: foundry_render::Lighting {
            ambient_lift: settings.ambient_lift as f32,
            shadow_floor: settings.shadow_floor as f32,
            floor_calm: settings.floor_calm as f32,
        },
        interactive,
        floor_z,
        // The floor-only plane: for the under-floor plane (plane bit 3) or
        // the fallback tiles.
        under_floor: settings.under_floor || settings.underfloor_plane,
        ..map_slicer::BackdropConfig::default()
    }
}

/// The floor reference of one painted elevation (`[backdrop] floor_mode =
/// "navmesh_flat"`, contracts 12.4 "Flattened floors"): the smooth field of
/// its walkable navmesh triangles (`foundry_render::FloorReference`), the
/// band's floor (`fallback`) far from them; on an exterior's ground level
/// the terrain (`far`) is the far height instead.
pub(crate) fn floor_reference(
    triangles: &[[[f32; 3]; 3]],
    fallback: Option<f32>,
    far: Option<&mir::GroundSampler>,
) -> map_slicer::FloorReference {
    let options = map_slicer::FloorReferenceOptions {
        fallback,
        ..map_slicer::FloorReferenceOptions::default()
    };
    match far {
        Some(sampler) => {
            map_slicer::FloorReference::from_triangles_with(triangles, &options, &|x, y| {
                sampler.height(x, y)
            })
        }
        None => map_slicer::FloorReference::from_triangles(triangles, &options),
    }
}

/// The structural filter of one painted elevation (`[backdrop]
/// structure_filter`, contracts 12.4): the table's dials over the
/// slicer's defaults, `upper` the floor fields of the elevations above.
/// `None` with the filter off.
pub(crate) fn structure(
    settings: &Backdrop,
    upper: Vec<map_slicer::FloorField>,
) -> Option<map_slicer::StructureFilter> {
    let st = settings.structure;
    st.on.then(|| map_slicer::StructureFilter {
        doorway_z: st.doorway_z as f32,
        min_slenderness: st.stilt_min_slenderness as f32,
        max_base_area: st.stilt_max_base_area as f32,
        upper_floor_fields: upper,
        ..map_slicer::StructureFilter::default()
    })
}

/// The floorplate of one painted elevation (`[backdrop.floorplate]`,
/// contracts 12.4): its walkable hexes and thresholds with the table's
/// dials. `None` when every strength is 0.
pub(crate) fn floorplate(
    settings: &Backdrop,
    walkable_hexes: Vec<i32>,
    threshold_hexes: Vec<i32>,
) -> Option<map_slicer::Floorplate> {
    let f = settings.floorplate;
    (f.edge_strength > 0.0 || f.threshold_strength > 0.0).then(|| map_slicer::Floorplate {
        walkable_hexes,
        threshold_hexes,
        edge_strength: (f.edge_strength as f32).min(0.8),
        edge_width_px: f.edge_width_px as f32,
        threshold_strength: (f.threshold_strength as f32).min(0.8),
    })
}

/// The references a quest or a script makes the player activate or names
/// (`mir::RefReason::QuestTarget` and `Script`): an activator, talking
/// activator or furniture named only by a package or by ownership is not
/// among them (contracts 12.4, "Interaction").
pub(crate) fn activation_named(mir: &mir::Mir) -> BTreeSet<mir::FormKey> {
    let Ok(records) = mir.records() else {
        return BTreeSet::new();
    };
    records
        .ref_referrals()
        .map(|all| {
            all.into_iter()
                .filter(|r| {
                    matches!(
                        r.reason,
                        mir::RefReason::QuestTarget | mir::RefReason::Script
                    )
                })
                .map(|r| r.reference)
                .collect()
        })
        .unwrap_or_default()
}

/// Cell side (source units) of the local floor field ([`floor_field`]).
pub(crate) const FLOOR_FIELD_CELL: f32 = 64.0;

/// The walkable navmesh triangles of `cells` (their corners, in the space
/// the cells are in: the scene's, turned by `world_yaw_deg`) that `keep`
/// accepts by navmesh form key, triangle index and corners.
pub(crate) fn walkable_triangles(
    cells: &[mir::CellDoc],
    keep: impl Fn(&str, u32, &[[f32; 3]; 3]) -> bool,
) -> Vec<[[f32; 3]; 3]> {
    let mut out = Vec::new();
    for cell in cells {
        for navmesh in &cell.navmeshes {
            let form = navmesh.form.to_string();
            for (i, t) in navmesh.triangles.iter().enumerate() {
                let corners = t
                    .vertices
                    .map(|v| navmesh.vertices.get(v as usize).copied());
                let [Some(a), Some(b), Some(c)] = corners else {
                    continue;
                };
                let tri = [a, b, c];
                if keep(&form, i as u32, &tri) {
                    out.push(tri);
                }
            }
        }
    }
    out
}

/// The local floor the ceiling cut is measured from on one painted
/// elevation (`[backdrop] local_floor_cut`, contracts 12.4): the field of
/// its walkable triangles, the band's floor (`fallback`) beyond their
/// reach; `None` when the option is off.
pub(crate) fn floor_field(
    settings: &Backdrop,
    triangles: &[[[f32; 3]; 3]],
    fallback: Option<f32>,
) -> Option<map_slicer::FloorField> {
    settings.local_floor_cut.then(|| {
        map_slicer::FloorField::from_triangles(triangles, FLOOR_FIELD_CELL).with_fallback(fallback)
    })
}

/// How far (source units) from a walkable triangle the ground level's
/// field keeps the navmesh's height ([`ground_field`]): about one field
/// cell, enough to close the holes stilts and posts punch in it.
pub(crate) const GROUND_FIELD_REACH: f32 = 64.0;

/// The local floor of an exterior's ground level (`[backdrop]
/// local_floor_cut`): the walkable triangles' height within
/// [`GROUND_FIELD_REACH`] of them, the terrain everywhere else, over the
/// whole window and a margin, in 64-unit cells. Under a deck the town
/// stands its stilts on, the navmesh has a hole and the terrain holds: the
/// stilts are cut [`Backdrop::ceiling_cut_z`] above the ground they stand
/// on, not above a deck or a rim the navmesh's reach would carry in (nor
/// above the far ground under the reference's origin, as without a field).
pub(crate) fn ground_field(
    triangles: &[[[f32; 3]; 3]],
    sampler: &mir::GroundSampler,
    window: &mir::MapWindow,
) -> map_slicer::FloorField {
    let near = map_slicer::FloorField::from_triangles_with_reach(
        triangles,
        FLOOR_FIELD_CELL,
        GROUND_FIELD_REACH,
    );
    let cell = FLOOR_FIELD_CELL;
    let margin = 8.0 * cell;
    let origin = [
        window.x_west - margin,
        window.y_north - window.size - margin,
    ];
    let side = ((window.size + 2.0 * margin) / cell).ceil().max(1.0) as u32;
    let mut heights = Vec::with_capacity(side as usize * side as usize);
    for row in 0..side {
        for column in 0..side {
            let x = origin[0] + (column as f32 + 0.5) * cell;
            let y = origin[1] + (row as f32 + 0.5) * cell;
            let h = near
                .height(x, y)
                .or_else(|| sampler.height(x, y))
                .unwrap_or(f32::NAN);
            heights.push(h);
        }
    }
    map_slicer::FloorField {
        origin,
        cell_size: cell,
        columns: side,
        rows: side,
        heights,
        reach: GROUND_FIELD_REACH,
        fallback: None,
    }
}

/// The floor tiles under one painted elevation's fade pixels
/// (`[backdrop] under_floor`, contracts 12.4): the ground image with the
/// statics' floor-only plane over it, cut into tiles for the squares under
/// the statics' fade plane (`map_terrain::build_fade_floor`), at most
/// `library_cap` drawn tiles; numbered as the builder takes them
/// (`map_builder::UnderFloor`). `None` when the slicer painted no
/// floor-only plane or nothing fades. `keep` is a district's context mask:
/// fade pixels outside it are not counted.
pub(crate) fn fade_floor(
    ground: Option<&map_terrain::GroundImage>,
    statics: &map_slicer::BackdropStatics,
    map: &quantize::PaletteMap,
    library_cap: usize,
    jobs: usize,
    keep: Option<&[bool]>,
) -> Result<Option<(map_builder::UnderFloor, map_terrain::FadeFloorReport)>, ConvertError> {
    let Some(under) = statics.under_floor.as_ref() else {
        return Ok(None);
    };
    if statics.width == 0 || statics.height == 0 || !statics.fade.iter().any(|f| *f != 0) {
        return Ok(None);
    }
    let mut fade = statics.fade.clone();
    if let Some(keep) = keep {
        let planes = backdrop::Planes {
            origin: statics.origin,
            width: statics.width,
            height: statics.height,
            colour: statics.colour.clone(),
            depth: statics.depth.clone(),
            fade: statics.fade.clone(),
        };
        let grid = HexGrid::default();
        for (at, f) in fade.iter_mut().enumerate() {
            let kept = pixel_hex(grid, &planes, at)
                .and_then(|h| usize::try_from(h).ok())
                .and_then(|h| keep.get(h).copied())
                .unwrap_or(false);
            if !kept {
                *f = 0;
            }
        }
    }
    let mut layers = Vec::new();
    if let Some(g) = ground {
        layers.push(map_terrain::IndexedPlane {
            origin: g.origin,
            width: g.width,
            height: g.height,
            pixels: &g.indexed,
        });
    }
    layers.push(map_terrain::IndexedPlane {
        origin: under.origin,
        width: under.width,
        height: under.height,
        pixels: &under.colour,
    });
    let fade_plane = map_terrain::IndexedPlane {
        origin: statics.origin,
        width: statics.width,
        height: statics.height,
        pixels: &fade,
    };
    let options = map_terrain::FadeFloorOptions {
        library_cap: library_cap.max(1),
        jobs: jobs.max(1),
        ..map_terrain::FadeFloorOptions::default()
    };
    let built =
        map_terrain::build_fade_floor(&layers, &fade_plane, None, map, &options).map_err(stage)?;
    if built.report.tiles_used == 0 {
        return Ok(None);
    }
    let (tiles, squares) = built.library_with_blank(map_builder::BLANK_SQUARE);
    Ok(Some((
        map_builder::UnderFloor::from_ground(tiles, &squares),
        built.report,
    )))
}

/// The coherent routes' walkway tone of one painted elevation (contracts
/// 12.4, "Routes"): the plan's corridor there, the thresholds (door hexes
/// and the landings of the crossings kept), and the `[routes]` numbers.
pub(crate) fn route_tone(
    settings: &crate::target_b::Routes,
    plan: &map_builder::routes::RoutePlan,
    elevation: u8,
    thresholds: Vec<i32>,
) -> map_slicer::RouteTone {
    map_slicer::RouteTone {
        corridor_hexes: plan.corridor(elevation).to_vec(),
        floor_lift: settings.route_floor_lift as f32,
        off_route_calm: settings.off_route_calm as f32,
        clearance_cut_z: settings.clearance_cut_z.map(|z| z as f32),
        threshold_hexes: thresholds,
    }
}

/// Base kinds that are always interactive under Target B (contracts 12.4,
/// "Interaction"): doors, containers, terminals, people and creatures,
/// and every item kind of the placement index (contracts 11.2).
pub(crate) const INTERACTIVE_KINDS: [&str; 21] = [
    "DOOR", "CONT", "TERM", "NPC_", "CREA", "WEAP", "ARMO", "AMMO", "MISC", "ALCH", "BOOK", "KEYM",
    "NOTE", "CLOT", "INGR", "CHIP", "CMNY", "CCRD", "CDCK", "IMOD", "RCPE",
];

/// Base kinds that are interactive under Target B when the base has a
/// script or a quest or script names the reference: activators, talking
/// activators and furniture.
pub(crate) const SCRIPTED_KINDS: [&str; 3] = ["ACTI", "TACT", "FURN"];

/// Target B's interactive set of one map and its usable scenery (contracts
/// 12.4, "Interaction"). `interactive` is the builder's set so far (the
/// declutter pass's protected references, `BuildOptions::interactive`);
/// the result adds every reference of `references` whose base kind is in
/// [`INTERACTIVE_KINDS`], or in [`SCRIPTED_KINDS`] with a base script (one
/// the sim attaches to the written object) or named by a quest or a script
/// (`activation`, [`activation_named`]). An activator, talking activator or
/// furniture without either is painted, even when the declutter pass kept
/// it for a package or an owner (a bed or chair an AI package names).
/// `usable` is the references of the result that are placed as scenery and
/// can be used: terminals, and the kept activators, talking activators and
/// furniture.
pub(crate) fn interaction(
    mir: &mir::Mir,
    references: &[mir::Reference],
    interactive: &BTreeSet<String>,
    activation: &BTreeSet<mir::FormKey>,
) -> Result<(BTreeSet<String>, BTreeSet<String>), ConvertError> {
    let records = mir.records().map_err(stage)?;
    let mut all = interactive.clone();
    let mut usable = BTreeSet::new();
    for r in references {
        let key = r.form.to_string();
        let kind = r.base_kind.as_deref().unwrap_or("");
        let named = activation.contains(&r.form);
        if SCRIPTED_KINDS.contains(&kind) {
            all.remove(&key);
        }
        let scripted = || {
            records
                .base_object(&r.base)
                .ok()
                .flatten()
                .is_some_and(|b| b.script.is_some())
        };
        let keep = INTERACTIVE_KINDS.contains(&kind)
            || (SCRIPTED_KINDS.contains(&kind) && (named || scripted()));
        if keep {
            all.insert(key.clone());
        }
        if kind == "TERM" || (SCRIPTED_KINDS.contains(&kind) && (named || scripted())) {
            usable.insert(key);
        }
    }
    Ok((all, usable))
}

/// The prototype flags of a map on either render target (contracts 12.4,
/// "Interaction", item 2): the usable scenery exactly as [`interaction`]
/// decides it (terminals, and the scripted or named activators, talking
/// activators and furniture), and no talkers yet ([`talkers`] fills them
/// once the map's critters are known). The tile target takes only this,
/// not the widened interactive set, so what it places and draws is
/// unchanged.
pub(crate) fn prototype_flags(
    mir: &mir::Mir,
    references: &[mir::Reference],
    activation: &BTreeSet<mir::FormKey>,
) -> Result<map_builder::Interaction, ConvertError> {
    let (_, usable) = interaction(mir, references, &BTreeSet::new(), activation)?;
    Ok(map_builder::Interaction {
        usable,
        talk: BTreeSet::new(),
    })
}

/// The critters of a map the player can talk to, on either render target:
/// every placed person (a reference to an `NPC_`), not creatures
/// (contracts 12.4, "Interaction"). A reference the MIR does not know
/// counts as a person.
pub(crate) fn talkers(
    mir: &mir::Mir,
    critters: &[map_builder::CritterPlacement],
) -> Result<BTreeSet<String>, ConvertError> {
    let records = mir.records().map_err(stage)?;
    let mut out = BTreeSet::new();
    for c in critters {
        let creature = c
            .reference
            .split('@')
            .next()
            .and_then(|k| k.parse::<mir::FormKey>().ok())
            .and_then(|k| records.placed_ref(&k).ok().flatten())
            .is_some_and(|row| row.kind == "creature" || row.base_sig.as_deref() == Some("CREA"));
        if !creature {
            out.insert(c.reference.clone());
        }
    }
    Ok(out)
}

/// Target B's clean examine text: the display name of every placed
/// reference's base record, by reference form key.
pub(crate) fn display_names<'a>(
    mir: &mir::Mir,
    references: &[mir::Reference],
    placed: impl Iterator<Item = &'a str>,
) -> std::collections::BTreeMap<String, String> {
    let mut names = std::collections::BTreeMap::new();
    let Ok(records) = mir.records() else {
        return names;
    };
    let placed: BTreeSet<&str> = placed.collect();
    for r in references {
        let key = r.form.to_string();
        if !placed.contains(key.as_str()) {
            continue;
        }
        if let Ok(Some(base)) = records.base_object(&r.base)
            && let Some(name) = base.name.filter(|n| !n.trim().is_empty())
        {
            names.insert(key, name);
        }
    }
    names
}

/// The composer's options of a map.
pub(crate) fn options(settings: &Backdrop) -> backdrop::Options {
    backdrop::Options {
        chunk_size: settings.chunk_size as u16,
        fade: settings.fade,
        lower_dim: settings.lower_level_dim as f32,
        lower_desaturate: settings.lower_level_desaturate as f32,
        lower_ceiling: settings.lower_level_ceiling as f32,
        lower_contrast: settings.lower_level_contrast as f32,
        lower_cool: settings.lower_level_cool as f32,
        // Plane bit 3, the under-floor plane (on in the profile).
        underfloor_plane: settings.underfloor_plane,
        ..backdrop::Options::default()
    }
}

/// The slicer's statics as planes; `None` when nothing was painted.
pub(crate) fn statics_planes(statics: &map_slicer::BackdropStatics) -> Option<backdrop::Planes> {
    (statics.width > 0 && statics.height > 0).then(|| backdrop::Planes {
        origin: statics.origin,
        width: statics.width,
        height: statics.height,
        colour: statics.colour.clone(),
        depth: statics.depth.clone(),
        fade: statics.fade.clone(),
    })
}

/// The ground image as planes (depth 0, no fade); `None` when it paints
/// nothing.
pub(crate) fn ground_planes(ground: &map_terrain::GroundImage) -> Option<backdrop::Planes> {
    ground
        .indexed
        .iter()
        .any(|c| *c != 0)
        .then(|| backdrop::Planes {
            origin: ground.origin,
            width: ground.width,
            height: ground.height,
            colour: ground.indexed.clone(),
            depth: Vec::new(),
            fade: Vec::new(),
        })
}

/// The hex a painted pixel belongs to: an upright pixel its depth's, a
/// floor pixel the hex under it.
fn pixel_hex(grid: HexGrid, planes: &backdrop::Planes, at: usize) -> Option<i32> {
    match planes.depth.get(at).copied().unwrap_or(0) {
        0 => {
            let width = planes.width as usize;
            let x = planes.origin[0] + (at % width) as i32;
            let y = planes.origin[1] + (at / width) as i32;
            grid.pick_hex([x, y])
        }
        d => Some(i32::from(d) - 1),
    }
}

/// Clears every painted pixel whose hex is not in `keep` (40,000 entries):
/// a district draws its own region and the margin past it, nothing more.
/// Returns the pixels cleared.
pub(crate) fn keep_context(planes: &mut backdrop::Planes, keep: &[bool]) -> u64 {
    let grid = HexGrid::default();
    let mut cleared = 0;
    for at in 0..planes.colour.len() {
        if planes.colour[at] == 0 {
            continue;
        }
        let kept = pixel_hex(grid, planes, at)
            .and_then(|h| usize::try_from(h).ok())
            .and_then(|h| keep.get(h).copied())
            .unwrap_or(false);
        if !kept {
            planes.colour[at] = 0;
            if let Some(d) = planes.depth.get_mut(at) {
                *d = 0;
            }
            if let Some(f) = planes.fade.get_mut(at) {
                *f = 0;
            }
            cleared += 1;
        }
    }
    cleared
}

/// A painted group pixel whose hex centre lies at most this many map
/// screen pixels below (nearer the camera than) an object's hex centre
/// stands level with it or behind it: it cannot hide the object, so a
/// cover by it is wrong (contracts 12.4, "Interaction").
pub(crate) const LEVEL_PIXELS: i64 = 6;

/// Whether the engine's pick test counts the painted pixel `(colour,
/// depth)` as covering a drawn pixel of an object on `hex` (flat or not):
/// a group pixel (colour not 0, depth at least 1) of a group at or past
/// the object's hex, or any group over a flat object.
pub(crate) fn covers(colour: u8, depth: u16, hex: i32, flat: bool) -> bool {
    colour != 0 && depth >= 1 && (flat || i32::from(depth) > hex)
}

/// Whether group hex `group` stands level with or behind `hex` on screen
/// ([`LEVEL_PIXELS`]).
fn level_or_behind(grid: HexGrid, group: i32, hex: i32) -> bool {
    match (grid.hex_center(group), grid.hex_center(hex)) {
        (Ok(g), Ok(h)) => g[1] <= h[1] + LEVEL_PIXELS,
        _ => false,
    }
}

/// What [`clear_picks`] did on one elevation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Clearance {
    /// Objects looked at (shown, with art).
    pub(crate) objects: usize,
    /// Objects with at least one wrongly covered pixel, and the pixels
    /// lowered.
    pub(crate) wrongly_covered: usize,
    pub(crate) lowered: u64,
}

/// Target B's pick clearance (contracts 12.4, "Interaction"): over every
/// drawn pixel of each shown object of `objects` (its elevation's, from
/// [`map_builder::drawn::drawn_objects`]), a painted upright pixel that the
/// engine's pick test counts as covering it ([`covers`]) while its group
/// stands level with or behind the object ([`LEVEL_PIXELS`]: the shelf a
/// box stands on, the wall a terminal is set in, the wall-face hex beside
/// a person) is lowered to group `hex - 1`, drawn before the object (to
/// the floor, depth 0, under a flat object or one on hex 0). Pixels of a
/// group in front of the object (a counter before a person) keep their
/// depth: they hide it as drawn. Depths only ever go down, so the order of
/// the objects does not matter.
pub(crate) fn clear_picks(
    planes: &mut backdrop::Planes,
    objects: &[&map_builder::drawn::DrawnObject],
) -> Clearance {
    let grid = HexGrid::default();
    let mut out = Clearance::default();
    if planes.depth.is_empty() {
        return out;
    }
    let width = i64::from(planes.width);
    let height = i64::from(planes.height);
    for o in objects {
        let Some(sprite) = o.sprite.as_ref().filter(|_| !o.hidden()) else {
            continue;
        };
        out.objects += 1;
        let flat = o.flat();
        let target: u16 = if flat || o.hex <= 0 { 0 } else { o.hex as u16 };
        let mut touched = false;
        for [x, y] in sprite.points() {
            let (px, py) = (
                x - i64::from(planes.origin[0]),
                y - i64::from(planes.origin[1]),
            );
            if px < 0 || py < 0 || px >= width || py >= height {
                continue;
            }
            let at = (py * width + px) as usize;
            let depth = planes.depth[at];
            if !covers(planes.colour[at], depth, o.hex, flat)
                || !(flat || level_or_behind(grid, i32::from(depth) - 1, o.hex))
                || depth <= target
            {
                continue;
            }
            planes.depth[at] = target;
            if target == 0
                && let Some(f) = planes.fade.get_mut(at)
            {
                *f = 0;
            }
            out.lowered += 1;
            touched = true;
        }
        out.wrongly_covered += usize::from(touched);
    }
    out
}

/// One interactive object's verdict in the interaction check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) reference: String,
    pub(crate) elevation: u8,
    pub(crate) hex: i32,
    /// Drawn pixels, and those the finished backdrop still covers in the
    /// pick test.
    pub(crate) opaque: usize,
    pub(crate) covered: usize,
    /// Covered pixels whose covering pixel carries the fade bit: shown
    /// inside the fade circle around the player, still no pick hit.
    pub(crate) faded: usize,
}

/// The engine's pick cover of every interactive object of a painted map
/// over its finished planes: `objects` the map's drawn objects, `refs` the
/// builder's object list (placements and critters, not blockers or grids),
/// `finished` the planes by elevation. Hidden objects are skipped.
pub(crate) fn check_picks(
    objects: &[map_builder::drawn::DrawnObject],
    refs: &[map_builder::ObjectRef],
    finished: &[(u8, Option<backdrop::Planes>)],
) -> Vec<Checked> {
    let by_id: std::collections::BTreeMap<(u8, u32), &map_builder::drawn::DrawnObject> =
        objects.iter().map(|o| ((o.elevation, o.id), o)).collect();
    let mut out = Vec::new();
    for r in refs.iter().filter(|r| !r.hidden) {
        let Some(o) = by_id.get(&(r.elevation, r.id)) else {
            continue;
        };
        let planes = finished
            .iter()
            .find(|(e, _)| *e == r.elevation)
            .and_then(|(_, p)| p.as_ref());
        let (opaque, covered, faded) = match (&o.sprite, planes) {
            (Some(sprite), Some(p)) => {
                let mut covered = 0;
                let mut faded = 0;
                for [x, y] in sprite.points() {
                    let (px, py) = (x - i64::from(p.origin[0]), y - i64::from(p.origin[1]));
                    if px < 0 || py < 0 || px >= i64::from(p.width) || py >= i64::from(p.height) {
                        continue;
                    }
                    let at = (py * i64::from(p.width) + px) as usize;
                    let depth = p.depth.get(at).copied().unwrap_or(0);
                    if covers(p.colour[at], depth, o.hex, o.flat()) {
                        covered += 1;
                        faded += usize::from(p.fade.get(at).is_some_and(|f| *f != 0));
                    }
                }
                (sprite.opaque(), covered, faded)
            }
            (Some(sprite), None) => (sprite.opaque(), 0, 0),
            (None, _) => (0, 0, 0),
        };
        out.push(Checked {
            reference: r.reference.clone(),
            elevation: r.elevation,
            hex: o.hex,
            opaque,
            covered,
            faded,
        });
    }
    out
}

/// The interaction guarantee's account of one painted map (contracts
/// 12.4, "Interaction"), for `map-report.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InteractionReport {
    /// The pick clearance per painted elevation.
    pub(crate) clearance: Vec<(u8, Clearance)>,
    /// Every shown interactive object over the finished planes.
    pub(crate) checked: Vec<Checked>,
    /// References the slicer handed over as objects (placements) that the
    /// written map does not hold: `<reference> (elevation <e>)`.
    pub(crate) dropped: Vec<String>,
}

/// Share of an object's drawn pixels the finished backdrop may still
/// cover (in front of it) before the check lists it.
pub(crate) const MOSTLY_HIDDEN: f64 = 0.5;

impl InteractionReport {
    /// The report lines (markdown list items), and the problems: objects
    /// without art, objects mostly hidden, unreachable ones (from the
    /// builder's `report`) and dropped references. A problem line starts
    /// `- **interaction check**`.
    pub(crate) fn lines(&self, built: Option<&map_builder::BackdropReport>) -> Vec<String> {
        let mut lines = Vec::new();
        let objects = self.checked.len();
        let covered: Vec<&Checked> = self.checked.iter().filter(|c| c.covered > 0).collect();
        let lowered: u64 = self.clearance.iter().map(|(_, c)| c.lowered).sum();
        let wrong: usize = self.clearance.iter().map(|(_, c)| c.wrongly_covered).sum();
        lines.push(format!(
            "- interaction: {objects} shown interactive objects; the pick clearance lowered {lowered} \
             painted pixels over {wrong} of them (group level with or behind the object); {} still \
             partly covered by painted geometry in front of them",
            covered.len()
        ));
        if let Some(b) = built {
            lines.push(format!(
                "- interaction: wall hexes left to interactive objects {}, opened for an approach {}",
                b.skipped_on_objects, b.opened_for_approach
            ));
        }
        let mut problems = Vec::new();
        let mut hidden = Vec::new();
        for c in &self.checked {
            if c.opaque == 0 {
                problems.push(format!(
                    "{} (elevation {} hex {}): no drawn pixel (art missing or empty)",
                    c.reference, c.elevation, c.hex
                ));
            } else if c.covered as f64 >= MOSTLY_HIDDEN * c.opaque as f64 {
                hidden.push(format!(
                    "{} (elevation {} hex {}): {} of {} drawn pixels ({} of them under faded pixels)",
                    c.reference, c.elevation, c.hex, c.covered, c.opaque, c.faded
                ));
            }
        }
        if !hidden.is_empty() {
            lines.push(format!(
                "- interaction: {} objects at least half hidden by painted geometry in front of \
                 them; where those pixels carry the fade bit the engine picks through them while \
                 they are faded around the player (SPEC-022 3.17.7, revision 6), elsewhere they \
                 cover as drawn:",
                hidden.len()
            ));
            for h in hidden {
                lines.push(format!("    - {h}"));
            }
        }
        if let Some(b) = built {
            for u in &b.unreachable {
                problems.push(format!(
                    "{u}: no walkable neighbour joined to the main walkable area"
                ));
            }
        }
        for d in &self.dropped {
            problems.push(format!(
                "{d}: an object of Target A's set that the map does not hold"
            ));
        }
        if problems.is_empty() {
            lines.push("- interaction check: no problem".to_owned());
        } else {
            lines.push(format!(
                "- **interaction check: {} problems**",
                problems.len()
            ));
            for p in problems {
                lines.push(format!("  - {p}"));
            }
        }
        lines
    }

    /// The number of problems [`Self::lines`] lists.
    pub(crate) fn problems(&self, built: Option<&map_builder::BackdropReport>) -> usize {
        self.lines(built)
            .iter()
            .filter(|l| l.starts_with("  - "))
            .count()
    }
}

/// One painted elevation of a map, ready to compose.
pub(crate) struct Painted {
    pub(crate) elevation: u8,
    pub(crate) ground: Option<backdrop::Planes>,
    pub(crate) statics: Option<backdrop::Planes>,
    /// What lies under the statics (`backdrop::ElevationInput::under_floor`):
    /// [`under_floor_planes`].
    pub(crate) under_floor: Option<backdrop::Planes>,
}

/// The under-floor plane of one painted elevation (contracts 12.4, "The
/// under-floor plane"): on the statics' canvas, the slicer's floor-only
/// plane where it paints, the ground image elsewhere; depth and fade 0.
/// `None` without a floor-only plane. The composer keeps it under upright
/// pixels only, and writes it only with `underfloor_plane` on.
pub(crate) fn under_floor_planes(
    ground: Option<&map_terrain::GroundImage>,
    statics: &map_slicer::BackdropStatics,
) -> Option<backdrop::Planes> {
    let under = statics.under_floor.as_ref()?;
    let (w, h) = (statics.width as i64, statics.height as i64);
    if w == 0 || h == 0 {
        return None;
    }
    let mut colour = vec![0u8; (w * h) as usize];
    let sample = |origin: [i32; 2], width: u32, height: u32, pixels: &[u8], x: i64, y: i64| {
        let (u, v) = (x - i64::from(origin[0]), y - i64::from(origin[1]));
        (u >= 0 && v >= 0 && u < i64::from(width) && v < i64::from(height))
            .then(|| pixels[(v * i64::from(width) + u) as usize])
            .filter(|c| *c != 0)
    };
    for row in 0..h {
        for col in 0..w {
            let (x, y) = (
                i64::from(statics.origin[0]) + col,
                i64::from(statics.origin[1]) + row,
            );
            let c = sample(under.origin, under.width, under.height, &under.colour, x, y)
                .or_else(|| {
                    ground.and_then(|g| sample(g.origin, g.width, g.height, &g.indexed, x, y))
                })
                .unwrap_or(0);
            colour[(row * w + col) as usize] = c;
        }
    }
    colour.iter().any(|c| *c != 0).then(|| backdrop::Planes {
        origin: statics.origin,
        width: statics.width,
        height: statics.height,
        colour,
        depth: Vec::new(),
        fade: Vec::new(),
    })
}

/// The finished planes of a map's elevations, by elevation (`None` where
/// nothing was painted).
pub(crate) type Finished = Vec<(u8, Option<backdrop::Planes>)>;

/// One elevation composed on its own (no lower context, nothing written):
/// a hub pocket's context run, the level below it (contracts 12.6).
pub(crate) fn compose_alone(
    painted: &Painted,
    settings: &Backdrop,
) -> Result<Option<backdrop::Planes>, ConvertError> {
    let options = options(settings);
    let input = backdrop::ElevationInput {
        elevation: painted.elevation,
        ground: painted.ground.as_ref(),
        statics: painted.statics.as_ref(),
        lower: None,
        under_floor: painted.under_floor.as_ref(),
    };
    Ok(backdrop::compose(&input, None, &options)
        .map_err(|err| stage(format!("context: {err}")))?
        .map(|c| c.planes))
}

/// Composes and writes the backdrop of `stem` (`maps/<stem>.bkd` and its
/// chunks): elevations lowest first, each finished one the lower context
/// of the next when `lower_level_dim` is above 0; `context` (a hub
/// pocket's level below, [`compose_alone`]) is the lowest one's. Returns
/// the report and the finished planes by elevation (`None` where nothing
/// was painted).
pub(crate) fn compose(
    layer: &mut emit::ModLayer,
    stem: &str,
    palette_file: &[u8],
    mut elevations: Vec<Painted>,
    context: Option<&backdrop::Planes>,
    settings: &Backdrop,
) -> Result<(backdrop::Report, Finished), ConvertError> {
    let options = options(settings);
    elevations.sort_by_key(|e| e.elevation);
    let with_context =
        settings.lower_level_dim > 0.0 && (elevations.len() > 1 || context.is_some());
    let table = if with_context {
        let palette = vault_formats::Palette::parse(palette_file).map_err(stage)?;
        Some(
            backdrop::lower_table_with(&palette, &backdrop::LowerTone::of(&options))
                .map_err(|e| stage(format!("{stem}: {e}")))?,
        )
    } else {
        None
    };
    // Each elevation composed once here for the next one's context; the
    // writer composes the same inputs again, to the same planes.
    let mut finished: Finished = Vec::new();
    for e in &elevations {
        let lower = if with_context {
            finished
                .iter()
                .rev()
                .find_map(|(_, p)| p.as_ref())
                .or(context)
        } else {
            None
        };
        let input = backdrop::ElevationInput {
            elevation: e.elevation,
            ground: e.ground.as_ref(),
            statics: e.statics.as_ref(),
            lower,
            under_floor: e.under_floor.as_ref(),
        };
        let done = backdrop::compose(&input, table.as_ref(), &options)
            .map_err(|err| stage(format!("{stem}: {err}")))?;
        finished.push((e.elevation, done.map(|c| c.planes)));
    }
    let mut inputs = Vec::new();
    for (k, e) in elevations.iter().enumerate() {
        let lower = if with_context {
            finished[..k]
                .iter()
                .rev()
                .find_map(|(_, p)| p.as_ref())
                .or(context)
        } else {
            None
        };
        inputs.push(backdrop::ElevationInput {
            elevation: e.elevation,
            ground: e.ground.as_ref(),
            statics: e.statics.as_ref(),
            lower,
            under_floor: e.under_floor.as_ref(),
        });
    }
    let report = backdrop::compose_and_write(layer, stem, palette_file, &inputs, &options)
        .map_err(|err| stage(format!("{stem}: {err}")))?;
    Ok((report, finished))
}

/// The map as the engine draws it over a painted elevation: the floor
/// pixels (depth 0), then hex by hex the objects on that hex (bottom-centre
/// at the hex centre plus shift and displacement) and the upright pixels
/// standing on it. In map screen space over [`map_terrain::Ground::bounds`],
/// as `map::compose_preview`. Wall blockers are never drawn.
pub(crate) fn preview(
    planes: Option<&backdrop::Planes>,
    art: &[map_slicer::ArtImage],
    placements: &[map_slicer::Placement],
) -> (Vec<u8>, u32, u32) {
    let (origin, width, height) = map_terrain::Ground::bounds();
    let mut canvas = vec![0u8; width as usize * height as usize];
    let put = |canvas: &mut Vec<u8>, x: i64, y: i64, c: u8| {
        let (cx, cy) = (x - i64::from(origin[0]), y - i64::from(origin[1]));
        if c != 0 && cx >= 0 && cy >= 0 && cx < i64::from(width) && cy < i64::from(height) {
            canvas[(cy * i64::from(width) + cx) as usize] = c;
        }
    };
    // Upright pixels by hex, in pixel order.
    let mut upright: Vec<(u16, usize)> = Vec::new();
    if let Some(p) = planes {
        let w = p.width as usize;
        for (at, c) in p.colour.iter().enumerate() {
            if *c == 0 {
                continue;
            }
            match p.depth.get(at).copied().unwrap_or(0) {
                0 => put(
                    &mut canvas,
                    i64::from(p.origin[0]) + (at % w) as i64,
                    i64::from(p.origin[1]) + (at / w) as i64,
                    *c,
                ),
                d => upright.push((d, at)),
            }
        }
    }
    upright.sort_unstable();
    let grid = HexGrid::default();
    let mut order: Vec<&map_slicer::Placement> = placements.iter().collect();
    order.sort_by_key(|p| p.hex);
    let mut next = 0usize;
    let mut draw_upright_to = |canvas: &mut Vec<u8>, hex: i64| {
        // Every upright pixel standing on a hex up to `hex`.
        let Some(p) = planes else { return };
        let w = p.width as usize;
        while next < upright.len() && i64::from(upright[next].0) - 1 <= hex {
            let at = upright[next].1;
            put(
                canvas,
                i64::from(p.origin[0]) + (at % w) as i64,
                i64::from(p.origin[1]) + (at / w) as i64,
                p.colour[at],
            );
            next += 1;
        }
    };
    for placement in order {
        draw_upright_to(&mut canvas, i64::from(placement.hex) - 1);
        let Some(art) = art.get(placement.art) else {
            continue;
        };
        let Ok(centre) = grid.hex_center(placement.hex) else {
            continue;
        };
        let x = centre[0] + i64::from(art.shift[0]) + i64::from(placement.displacement[0]);
        let bottom = centre[1] + i64::from(art.shift[1]) + i64::from(placement.displacement[1]);
        let left = x - i64::from(art.width / 2);
        let top = bottom - i64::from(art.height) + 1;
        for row in 0..i64::from(art.height) {
            for column in 0..i64::from(art.width) {
                let pixel = art.pixels[(row * i64::from(art.width) + column) as usize];
                put(&mut canvas, left + column, top + row, pixel);
            }
        }
    }
    draw_upright_to(&mut canvas, i64::MAX);
    (canvas, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(origin: [i32; 2], width: u32, height: u32) -> backdrop::Planes {
        backdrop::Planes::blank(origin, width, height)
    }

    #[test]
    fn a_district_keeps_only_its_context_hexes() {
        let grid = HexGrid::default();
        let a = grid.hex_center(20_100).unwrap();
        let b = grid.hex_center(20_150).unwrap();
        let origin = [a[0].min(b[0]) as i32 - 4, a[1].min(b[1]) as i32 - 4];
        let width = (a[0].max(b[0]) - a[0].min(b[0])) as u32 + 9;
        let height = (a[1].max(b[1]) - a[1].min(b[1])) as u32 + 9;
        let mut p = planes(origin, width, height);
        let at = |c: [i64; 2]| {
            ((c[1] as i32 - origin[1]) as usize) * width as usize
                + (c[0] as i32 - origin[0]) as usize
        };
        // A floor pixel at each hex centre, and an upright pixel of hex
        // 20,150 drawn over hex 20,100's centre's neighbour.
        p.colour[at(a)] = 5;
        p.colour[at(b)] = 6;
        let up = at([a[0] + 1, a[1]]);
        p.colour[up] = 7;
        p.depth[up] = 20_151;
        p.fade[up] = 1;
        let mut keep = vec![false; 40_000];
        keep[20_100] = true;
        let cleared = keep_context(&mut p, &keep);
        assert_eq!(cleared, 2);
        assert_eq!(p.colour[at(a)], 5);
        assert_eq!(p.colour[at(b)], 0);
        assert_eq!((p.colour[up], p.depth[up], p.fade[up]), (0, 0, 0));
    }

    /// An object on `hex` drawn as a 1 by 3 column ending at its hex
    /// centre.
    fn drawn(id: u32, hex: i32, flags: u32) -> map_builder::drawn::DrawnObject {
        let c = HexGrid::default().hex_center(hex).unwrap();
        map_builder::drawn::DrawnObject {
            id,
            pid: 0x0000_0001,
            elevation: 0,
            hex,
            flags,
            art_id: 0,
            sprite: Some(map_builder::drawn::DrawnSprite {
                left: c[0],
                top: c[1] - 2,
                width: 1,
                height: 3,
                mask: vec![true; 3],
            }),
        }
    }

    #[test]
    fn the_pick_clearance_lowers_covers_level_with_or_behind_and_keeps_those_in_front() {
        let grid = HexGrid::default();
        let hex = 20_100;
        let c = grid.hex_center(hex).unwrap();
        let mut p = planes([c[0] as i32, c[1] as i32 - 2], 1, 3);
        p.colour = vec![3, 4, 5];
        // Top: the object's own hex (its shelf); middle: a hex two rows
        // in front of it (a counter); bottom: the next hex of its row (to
        // the west, level with it on screen), faded.
        p.depth = vec![hex as u16 + 1, hex as u16 + 401, hex as u16 + 2];
        p.fade = vec![0, 1, 1];
        let box_ = drawn(7, hex, 0);
        let before = check_picks(
            std::slice::from_ref(&box_),
            &[map_builder::ObjectRef {
                reference: "r".into(),
                elevation: 0,
                id: 7,
                hex,
                pid: 1,
                hidden: false,
            }],
            &[(0, Some(p.clone()))],
        );
        assert_eq!(
            (before[0].opaque, before[0].covered, before[0].faded),
            (3, 3, 2)
        );
        let done = clear_picks(&mut p, &[&box_]);
        assert_eq!(
            done,
            Clearance {
                objects: 1,
                wrongly_covered: 1,
                lowered: 2
            }
        );
        // Lowered to the hex before the object's, drawn before it.
        assert_eq!(p.depth, vec![hex as u16, hex as u16 + 401, hex as u16]);
        // The counter in front still hides the middle pixel in the pick
        // test, as it does on screen.
        let refs = [map_builder::ObjectRef {
            reference: "r".into(),
            elevation: 0,
            id: 7,
            hex,
            pid: 1,
            hidden: false,
        }];
        let after = check_picks(std::slice::from_ref(&box_), &refs, &[(0, Some(p.clone()))]);
        assert_eq!((after[0].covered, after[0].faded), (1, 1));
        // Idempotent.
        assert_eq!(clear_picks(&mut p, &[&box_]).lowered, 0);
        // A flat object is uncovered to the floor, its fade bit cleared.
        let mut q = planes([c[0] as i32, c[1] as i32 - 2], 1, 3);
        q.colour = vec![3, 4, 5];
        q.depth = vec![hex as u16 - 50, hex as u16 + 1, 0];
        q.fade = vec![1, 1, 0];
        let flat = drawn(8, hex, 0x8);
        assert_eq!(clear_picks(&mut q, &[&flat]).lowered, 2);
        assert_eq!((q.depth, q.fade), (vec![0, 0, 0], vec![0, 0, 0]));
        // A hidden object is left alone.
        let mut r = planes([c[0] as i32, c[1] as i32 - 2], 1, 3);
        r.colour = vec![3, 4, 5];
        r.depth = vec![hex as u16 + 1; 3];
        assert_eq!(clear_picks(&mut r, &[&drawn(9, hex, 0x1)]).objects, 0);
    }

    fn statics_with_fade(hex: i32) -> map_slicer::BackdropStatics {
        // A 12 by 12 patch around the hex centre: upright and faded in its
        // middle, with a floor-only plane under all of it.
        let c = HexGrid::default().hex_center(hex).unwrap();
        let origin = [c[0] as i32 - 6, c[1] as i32 - 6];
        let n = 144;
        let mut colour = vec![40u8; n];
        let mut depth = vec![0u16; n];
        let mut fade = vec![0u8; n];
        for at in 0..n {
            let (x, y) = (at % 12, at / 12);
            if (3..9).contains(&x) && (3..9).contains(&y) {
                colour[at] = 90;
                depth[at] = hex as u16 + 1;
                fade[at] = 1;
            }
        }
        map_slicer::BackdropStatics {
            origin,
            width: 12,
            height: 12,
            colour,
            depth,
            fade,
            wall_hexes: Vec::new(),
            under_floor: Some(map_slicer::UnderFloor {
                origin,
                width: 12,
                height: 12,
                colour: vec![40u8; n],
            }),
            stats: map_slicer::BackdropStats::default(),
        }
    }

    #[test]
    fn faded_paint_gets_floor_tiles_within_the_cap_and_only_with_a_floor_plane() {
        let palette = vault_formats::Palette::parse(&quantize::fixture::synthetic_palette())
            .expect("palette");
        let map = quantize::PaletteMap::new(&palette);
        let hex = 20_100;
        let statics = statics_with_fade(hex);
        let (under, report) = fade_floor(None, &statics, &map, 4, 1, None)
            .unwrap()
            .expect("floor tiles under the fade");
        assert!(
            report.fade_pixels == 36 && report.fade_squares >= 1,
            "{report:?}"
        );
        assert!(
            report.tiles_used >= 1 && report.tiles_used <= 4,
            "{report:?}"
        );
        assert_eq!(under.squares.len(), 10_000);
        // Every square the tiles cover names a tile; the rest are blank.
        let drawn: Vec<usize> = under
            .squares
            .iter()
            .filter_map(|s| under.tile_of(*s))
            .collect();
        assert_eq!(drawn.len(), report.covered_squares);
        assert!(drawn.iter().all(|k| *k < under.tiles.len()));
        // The cap holds.
        if let Some((_, two)) = fade_floor(None, &statics, &map, 2, 1, None).unwrap() {
            assert!(two.tiles_used <= 2, "{two:?}");
        }
        // A district whose context leaves the hex out has nothing to cover.
        let keep = vec![false; 40_000];
        assert!(
            fade_floor(None, &statics, &map, 4, 1, Some(&keep))
                .unwrap()
                .is_none()
        );
        // Without the floor-only plane (under_floor off) nothing is made.
        let mut plain = statics.clone();
        plain.under_floor = None;
        assert!(
            fade_floor(None, &plain, &map, 4, 1, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_ground_field_keeps_the_navmesh_near_it_and_the_terrain_elsewhere() {
        // A raised walkway (z 300) over flat terrain (z 0): its own height
        // on and next to it, the terrain under a deck or stilt far from it.
        let window = mir::MapWindow {
            x_west: 0.0,
            y_north: 2_000.0,
            size: 2_000.0,
        };
        let walk = [
            [
                [400.0, 400.0, 300.0],
                [800.0, 400.0, 300.0],
                [400.0, 800.0, 300.0],
            ],
            [
                [800.0, 400.0, 300.0],
                [800.0, 800.0, 300.0],
                [400.0, 800.0, 300.0],
            ],
        ];
        let field = ground_field(&walk, &mir::GroundSampler::flat(0.0), &window);
        assert!(field.columns > 30 && field.rows == field.columns);
        assert!((field.height(600.0, 600.0).unwrap() - 300.0).abs() < 1.0);
        // Just past its edge (inside the reach): still the walkway.
        assert!((field.height(830.0, 600.0).unwrap() - 300.0).abs() < 60.0);
        // Far from it: the terrain, not the walkway carried out.
        assert!(field.height(1_600.0, 1_600.0).unwrap().abs() < 1.0);
        assert!(field.height(100.0, 1_800.0).unwrap().abs() < 1.0);
        assert_eq!(field.fallback, None);
    }

    #[test]
    fn the_floor_field_and_the_route_tone_follow_the_settings() {
        let tri = [[0.0, 0.0, 10.0], [128.0, 0.0, 10.0], [0.0, 128.0, 10.0]];
        let on = Backdrop::default();
        let field = floor_field(&on, &[tri], Some(5.0)).expect("on by default");
        assert_eq!(field.fallback, Some(5.0));
        assert!(field.columns > 0 && field.rows > 0);
        let off = Backdrop {
            local_floor_cut: false,
            ..Backdrop::default()
        };
        assert!(floor_field(&off, &[tri], None).is_none());
        let settings = crate::target_b::Routes {
            coherent_routes: true,
            ..crate::target_b::Routes::default()
        };
        let plan = map_builder::routes::RoutePlan {
            map: 0,
            options: map_builder::routes::RouteOptions::default(),
            entrances: Vec::new(),
            elevations: vec![
                map_builder::routes::ElevationRoutes::default(),
                map_builder::routes::ElevationRoutes {
                    elevation: 1,
                    path: vec![5],
                    corridor: vec![4, 5, 6],
                    closed: Vec::new(),
                },
            ],
            contacts: Vec::new(),
            destinations: Vec::new(),
            occupied: Vec::new(),
            pockets: Vec::new(),
            report: map_builder::routes::RouteReport::default(),
        };
        let tone = route_tone(&settings, &plan, 1, vec![9]);
        assert_eq!(tone.corridor_hexes, vec![4, 5, 6]);
        assert_eq!(tone.threshold_hexes, vec![9]);
        assert_eq!(tone.clearance_cut_z, Some(150.0));
        assert!((tone.floor_lift - 0.10).abs() < 1e-6);
        assert!(
            route_tone(&settings, &plan, 0, Vec::new())
                .corridor_hexes
                .is_empty()
        );
    }

    #[test]
    fn the_preview_sorts_upright_pixels_by_their_hex() {
        let grid = HexGrid::default();
        let hex = 20_100;
        let c = grid.hex_center(hex).unwrap();
        let mut p = planes([c[0] as i32, c[1] as i32 - 2], 1, 3);
        // Floor at the top pixel, then two upright pixels: one of a hex
        // before the object's (drawn under it), one after (over it).
        p.colour = vec![3, 4, 5];
        p.depth = vec![0, hex as u16, hex as u16 + 2];
        let art = vec![map_slicer::ArtImage {
            category: map_slicer::ArtCategory::Scenery,
            width: 1,
            height: 3,
            pixels: vec![9, 9, 9],
            shift: [0, 0],
            source: "s".into(),
        }];
        let placements = vec![map_slicer::Placement {
            art: 0,
            hex,
            displacement: [0, 0],
            role: map_slicer::Role::Scenery,
            reference: "r".into(),
            blocking: true,
            run: None,
        }];
        let (canvas, width, _) = preview(Some(&p), &art, &placements);
        let (origin, _, _) = map_terrain::Ground::bounds();
        let px = |x: i64, y: i64| {
            canvas[((y - i64::from(origin[1])) * i64::from(width) + x - i64::from(origin[0]))
                as usize]
        };
        // The object covers every pixel but the last, which stands later.
        assert_eq!(px(c[0], c[1] - 2), 9);
        assert_eq!(px(c[0], c[1] - 1), 9);
        assert_eq!(px(c[0], c[1]), 5);
    }
}
