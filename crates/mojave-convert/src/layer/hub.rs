//! Town-map hubs (`hub = true` in a layer file; contracts 12.6). With the
//! key off nothing here runs and no output byte changes.
//!
//! The layer's first map is an exterior of stacked levels (`levels =
//! "auto"`). Everything is derived from the data: the levels pass's
//! walkable ground, the teleport doors, the named people and the
//! references a quest or a script names. No town, identifier or model is
//! special.
//!
//! 1. **Plan** ([`plan_maps`]): the exterior once at the focus fit's probe
//!    spacing (its whole navmesh in the camera box), with its levels; the
//!    layer's other maps as usual; then [`map_builder::hub::plan_hub`] on
//!    the facts ([`facts`]) with the label width of the base game's label
//!    font. One map per pocket ([`HubPlan::pockets`]): that level alone on
//!    elevation 0, its own window and spacing by the focus fit over that
//!    level's destinations (and its portal, crossings and entrance target),
//!    `BuildOptions::hub = plan.pocket_build(level)`, no stairs between
//!    pockets; the level below at the pocket's window and spacing is kept
//!    as a context run (sliced and painted for the composer's `lower`,
//!    never built). Every interior with `plan.interior_build(stem)`.
//! 2. **Configure** ([`configure`], after the backdrop, routes and
//!    floorplate passes): every painted run of a hub map gets
//!    `cut_caps` and `exit_door_twins`, a pocket's run the sealed
//!    [`map_slicer::Pocket`] of its walkable hexes; the context run takes
//!    its own floor reference, floor field and structural filter.
//! 3. **Exit patches** ([`exit_marks`], [`stamp`]): the builder places the
//!    exit grids on its final walkable set, which the painted walls change,
//!    so they are known only after the build. Every exit grid of a hub map
//!    (town-map exits, door links, stub exits) is stamped into the floor
//!    pixels of the elevation's ground image, painted statics and
//!    under-floor plane with `foundry_render::ExitStamp`, the slicer's and
//!    the ground image's own look, before the composer runs.
//! 4. **Finish** ([`finish`], after the backdrops are composed):
//!    `plan.finish(&built.maps)`; the entrances' lookup names made unique
//!    and set in `data/maps.txt`; the town picture ([`town_picture`]) as an
//!    interface FRM; `data/city.txt` from the base file the engine mounts
//!    (patch archive over the main one), the base areas off, the world's
//!    size from `data/worldmap.txt`, one entrance per built entrance, the
//!    start map checked to be one of them; `ModLayer::set_hub`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use foundry_render::{Texture, TextureSource};
use map_builder::hub::{
    ContentKind, EntranceKind, HubContent, HubCrossing, HubDoor, HubInput, HubInterior,
    HubInteriorDoor, HubLevel, HubPlan, HubReport,
};
use map_slicer::townmap::{
    EntranceOutline, TownEntrance, TownMap, TownMapInput, TownMapOptions, TownPiece,
};
use mir::{CellLocation, Mir};
use quantize::PaletteMap;

use super::{
    ConvertError, DistrictInput, Inputs, LayerMap, MapRun, Plan, Terrain, focus_fit_from,
    focus_probe, plan_exterior_with, plan_one, stage,
};

/// What makes a map of the plan part of a hub.
#[derive(Debug, Clone)]
pub(super) struct HubOf {
    /// The hub's display name.
    pub(super) name: String,
    /// The pocket's level; `None` for an interior.
    pub(super) level: Option<u8>,
    /// How many pockets the hub has.
    pub(super) of: usize,
    /// The level of every exterior reference (the plan's owners, then the
    /// level split's), by form key.
    pub(super) levels: Arc<BTreeMap<String, u8>>,
}

impl HubOf {
    /// Whether this map lists `reference` (a pocket lists only what its
    /// level owns; a reference of no level goes on the lowest pocket).
    pub(super) fn owns(&self, reference: &str, lowest: u8) -> bool {
        match self.level {
            None => true,
            Some(level) => self.levels.get(reference).copied().unwrap_or(lowest) == level,
        }
    }
}

/// The hub's plan and the facts its town picture is drawn from.
pub(super) struct HubState {
    pub(super) plan: HubPlan,
    pub(super) name: String,
    pub(super) stem: String,
    /// The whole exterior at the probe spacing (turned source space).
    references: Vec<mir::Reference>,
    window: mir::MapWindow,
    sampler: mir::GroundSampler,
    projection: foundry_render::Projection,
    calibration: foundry_render::Calibration,
    worldspace: String,
    tone: map_terrain::TerrainOptions,
    /// Walkable samples per level, and (after [`joins`]) those on the
    /// ground each pocket's entrance reaches.
    samples: BTreeMap<u8, Vec<[f64; 2]>>,
    pub(super) reached: BTreeMap<u8, Vec<[f64; 2]>>,
    spacing: f64,
    pub(super) lowest: u8,
    pub(super) lines: Vec<String>,
}

/// The base kinds drawn in the town picture.
const PICTURE_KINDS: [&str; 9] = [
    "STAT", "SCOL", "MSTT", "TREE", "DOOR", "ACTI", "TACT", "FURN", "LIGH",
];

/// The town picture's least marker spacing and largest marker shift,
/// pixels (the engine's triangle is 25 by 13).
pub(super) const MARKER_SPACING_PX: f32 = 26.0;
pub(super) const MARKER_MAX_SHIFT_PX: f32 = 40.0;

/// Source units around the framed region ([`town_region`]).
pub(super) const REGION_MARGIN: f32 = 96.0;

/// Plans every map of a hub layer into `plan` (module notes, step 1).
pub(super) fn plan_maps(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let fail = |m: String| stage(format!("hub: {m}"));
    let Some(first) = maps.first() else {
        return Err(fail("the layer has no map".into()));
    };
    let one = inputs.for_map(&first.slice);
    if first.slice.is_interior() || one.districts()?.is_some() {
        return Err(fail(format!(
            "the start map {} must be an exterior without districts",
            first.slice.map_stem()
        )));
    }
    // The whole exterior, its navmesh in the camera box, with its levels.
    let probe_inputs = focus_probe(&one, mir)?;
    let mut probe_stairs = Vec::new();
    let (whole, split) = plan_exterior_with(&probe_inputs, mir, 0, &mut probe_stairs, None, None)?;
    let Some(split) = split.filter(|s| s.level_count() > 1) else {
        return Err(fail(format!(
            "the start map {} has one level: a hub needs levels = \"auto\" and stacked levels",
            whole.stem
        )));
    };
    // The layer's other maps, numbered from 0 for now (moved behind the
    // pockets below).
    for map in &maps[1..] {
        plan_one(inputs, mir, maps, map, plan)?;
    }
    let (input, levels) = facts(inputs, mir, &whole, &split, &plan.maps)?;
    let font = inputs.f2_file(emit::townmap::LABEL_FONT_FILE)?;
    let measure = |text: &str| emit::townmap::label_width(&font, text).unwrap_or(u32::MAX);
    let hub_plan = map_builder::hub::plan_hub(&input, &measure).map_err(stage)?;
    let mut lines = vec![format!(
        "plan: {} levels, {} pockets ({}), {} skipped, {} interiors, {} entrances",
        input.levels.len(),
        hub_plan.pockets.len(),
        hub_plan
            .pockets
            .iter()
            .map(|p| format!("level {} `{}`", p.level, p.stem))
            .collect::<Vec<_>>()
            .join(", "),
        hub_plan.skipped.len(),
        hub_plan.interiors.len(),
        hub_plan.entrances.len()
    )];
    let levels = Arc::new(levels);
    let of = hub_plan.pockets.len();
    let lowest = hub_plan.pockets.first().map_or(0, |p| p.level);

    // One map per pocket.
    let mut pockets: Vec<MapRun> = Vec::new();
    for (k, pocket) in hub_plan.pockets.iter().enumerate() {
        let mut extra: Vec<[f64; 2]> = vec![pocket.entrance_target];
        extra.extend(
            hub_plan
                .portals
                .iter()
                .filter(|p| p.map == pocket.stem)
                .map(|p| [f64::from(p.position[0]), f64::from(p.position[1])]),
        );
        extra.extend(
            hub_plan
                .patches
                .iter()
                .filter(|p| p.level == pocket.level)
                .map(|p| [f64::from(p.point[0]), f64::from(p.point[1])]),
        );
        let fitted = focus_fit_from(
            &one,
            mir,
            maps,
            &probe_inputs,
            &whole,
            &probe_stairs,
            Some(pocket.level),
            &extra,
        )?;
        let mut pocket_inputs = fitted.inputs.clone();
        pocket_inputs.slice.map = Some(pocket.stem.clone());
        let (mut map, _) = plan_exterior_with(
            &pocket_inputs,
            mir,
            k,
            &mut Vec::new(),
            Some(&DistrictInput {
                window: fitted.window,
                levels: Some(&split),
            }),
            None,
        )?;
        let mut runs = std::mem::take(&mut map.runs);
        let own_at = runs
            .iter()
            .position(|r| r.elevation == pocket.level)
            .ok_or_else(|| {
                fail(format!(
                    "pocket {}: level {} has no run",
                    pocket.stem, pocket.level
                ))
            })?;
        let mut own = runs.remove(own_at);
        let below = pocket
            .level
            .checked_sub(1)
            .and_then(|b| runs.iter().position(|r| r.elevation == b))
            .map(|at| runs.remove(at));
        own.label = format!("{} elevation 0 (level {})", pocket.stem, pocket.level);
        own.what = format!("pocket of level {}: {}", pocket.level, own.what);
        own.elevation = 0;
        own.context = None;
        map.runs = vec![own];
        map.context_run = below.map(|mut c| {
            c.label = format!(
                "{} context (level {} under level {})",
                pocket.stem, c.elevation, pocket.level
            );
            c.context = None;
            Box::new(c)
        });
        map.stem = pocket.stem.clone();
        map.entrance_elevation = Some(0);
        map.build_options.view_box_only = true;
        map.build_options.entrance_near = Some([
            pocket.entrance_target[0] as f32,
            pocket.entrance_target[1] as f32,
        ]);
        map.build_options.entrance_in_main = true;
        map.build_options.hub = hub_plan.pocket_build(pocket.level);
        map.split_lines.extend(fitted.lines);
        map.split_lines.push(format!(
            "hub pocket: level {} of `{}` as `{}` (label \"{}\"), entrance sought near ({:.0}, \
             {:.0}) from {}{}",
            pocket.level,
            input.stem,
            pocket.stem,
            pocket.label,
            pocket.entrance_target[0],
            pocket.entrance_target[1],
            pocket.entrance_from,
            pocket
                .stem_note
                .as_ref()
                .map_or(String::new(), |n| format!("; {n}"))
        ));
        map.hub = Some(HubOf {
            name: hub_plan.name.clone(),
            level: Some(pocket.level),
            of,
            levels: levels.clone(),
        });
        pockets.push(map);
    }
    // The interiors.
    for map in &mut plan.maps {
        if let Some(build) = hub_plan.interior_build(&map.stem) {
            map.build_options.hub = Some(build);
            map.hub = Some(HubOf {
                name: hub_plan.name.clone(),
                level: None,
                of,
                levels: levels.clone(),
            });
        }
    }
    // Pockets first: the start map is the lowest pocket.
    let n = pockets.len();
    for stair in &mut plan.stairs {
        for end in &mut stair.ends {
            end.map += n;
        }
    }
    plan.maps.splice(0..0, pockets);
    for s in &hub_plan.skipped {
        lines.push(format!("level {} skipped: {}", s.level, s.reason));
    }
    let tone = map_terrain::TerrainOptions {
        jobs: inputs.jobs,
        texture_lod_bias: crate::map::GROUND_LOD_BIAS,
        tone: crate::map::terrain_tone(
            &whole.inputs.slice,
            &whole.runs[0].slicer_config,
            whole.readability.ground_calm,
        ),
        vertex_color_floor: whole.inputs.slice.vertex_color_floor.unwrap_or(0.0),
        ..map_terrain::TerrainOptions::default()
    };
    let samples = input
        .levels
        .iter()
        .map(|l| (l.level, l.samples.clone()))
        .collect();
    plan.hub = Some(HubState {
        name: hub_plan.name.clone(),
        stem: input.stem.clone(),
        plan: hub_plan,
        references: whole.references,
        window: whole.window,
        sampler: whole.sampler,
        projection: whole.projection,
        calibration: whole.calibration,
        worldspace: whole.worldspace,
        tone,
        samples,
        reached: BTreeMap::new(),
        spacing: input.spacing,
        lowest,
        lines,
    });
    Ok(())
}

/// The hub's display name: the name most of the exterior's cells carry,
/// else the leading words two or more of the interiors' names share (a
/// town's shops and decks carry its name), else the longest leading words of
/// an interior's name that, run together, begin most of the exterior cells'
/// editor ids, else the stem in title case.
fn display_name(
    cells: &[Option<&str>],
    editor_ids: &[&str],
    interiors: &[&str],
    stem: &str,
) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for c in cells {
        if let Some(n) = c.map(str::trim).filter(|n| !n.is_empty()) {
            *counts.entry(n).or_default() += 1;
        }
    }
    let best = counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(n, _)| (*n).to_owned());
    let ok = |n: &String| emit::city::lookup_name_ok(n) && !n.contains(';');
    let shared = || -> Option<String> {
        let mut best: Option<Vec<&str>> = None;
        for (k, a) in interiors.iter().enumerate() {
            for b in &interiors[k + 1..] {
                let common: Vec<&str> = a
                    .split_whitespace()
                    .zip(b.split_whitespace())
                    .take_while(|(x, y)| x == y)
                    .map(|(x, _)| x)
                    .collect();
                if !common.is_empty() && best.as_ref().is_none_or(|c| common.len() > c.len()) {
                    best = Some(common);
                }
            }
        }
        best.map(|w| w.join(" "))
    };
    let squash = |t: &str| -> String {
        t.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let in_ids = || -> Option<String> {
        let ids: Vec<String> = editor_ids.iter().map(|i| squash(i)).collect();
        let mut found: Option<Vec<&str>> = None;
        for name in interiors {
            let words: Vec<&str> = name.split_whitespace().collect();
            for n in (1..=words.len()).rev() {
                let head = squash(&words[..n].join(""));
                let hits = ids.iter().filter(|i| i.starts_with(&head)).count();
                if !head.is_empty() && 2 * hits > ids.len() {
                    if found.as_ref().is_none_or(|f| n > f.len()) {
                        found = Some(words[..n].to_vec());
                    }
                    break;
                }
            }
        }
        found.map(|w| w.join(" "))
    };
    best.filter(ok)
        .or_else(|| shared().filter(ok))
        .or_else(|| in_ids().filter(ok))
        .unwrap_or_else(|| {
            let mut c = stem.chars();
            c.next().map_or(String::new(), |f| {
                f.to_ascii_uppercase().to_string() + c.as_str()
            })
        })
}

/// The facts [`map_builder::hub::plan_hub`] reads (module notes, step 1),
/// and the level of every exterior reference the split places.
fn facts(
    inputs: &Inputs,
    mir: &Mir,
    whole: &MapRun,
    split: &map_builder::levels::LevelSplit,
    others: &[MapRun],
) -> Result<(HubInput, BTreeMap<String, u8>), ConvertError> {
    let frame = map_builder::walk::Frame::new(&whole.window, &whole.projection).map_err(stage)?;
    let count = usize::from(split.level_count());
    let mut masks = vec![vec![false; 40_000]; count];
    for run in &whole.runs {
        let Some(mask) = masks.get_mut(usize::from(run.elevation)) else {
            continue;
        };
        for &h in run.slicer_config.landmark_walkers.iter().flatten() {
            if let Some(m) = usize::try_from(h).ok().and_then(|h| mask.get_mut(h)) {
                *m = true;
            }
        }
    }
    let samples = map_builder::districts::WalkSamples::from_masks(&frame, &masks);
    let levels: Vec<HubLevel> = (0..count)
        .map(|k| {
            let z = split
                .levels
                .iter()
                .find(|l| usize::from(l.level) == k)
                .map_or(0.0, |l| (l.z_range[0] + l.z_range[1]) * 0.5);
            HubLevel {
                level: k as u8,
                samples: samples.elevations.get(k).cloned().unwrap_or_default(),
                height: z,
            }
        })
        .collect();
    // A person stands on the surface under it; any other reference is
    // the level whose run draws it (`plan_exterior_with`: its
    // `reference_level`, else the ground level, which draws everything).
    let standing = |p: [f32; 3]| {
        split
            .level_of_point(p)
            .or_else(|| split.reference_level(p))
            .unwrap_or(0)
    };
    let placed = |p: [f32; 3]| split.reference_level(p).unwrap_or(0);
    let records = mir.records().map_err(stage)?;
    let mut why: BTreeMap<String, ContentKind> = BTreeMap::new();
    for r in records.ref_referrals().unwrap_or_default() {
        let kind = match r.reason {
            mir::RefReason::QuestTarget => ContentKind::Quest,
            mir::RefReason::Script => ContentKind::Script,
            _ => continue,
        };
        let slot = why.entry(r.reference.to_string()).or_insert(kind);
        *slot = (*slot).min(kind);
    }
    let index = crate::critters::read_index(inputs)?;
    let names: BTreeMap<&str, &str> = index
        .iter()
        .filter_map(|e| {
            e.name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| (e.actor.as_str(), n))
        })
        .collect();
    let mut doors = Vec::new();
    let mut content = Vec::new();
    let mut level_map: BTreeMap<String, u8> = BTreeMap::new();
    for r in &whole.references {
        let key = r.form.to_string();
        let p = r.transform.position;
        let critter = matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"));
        let level = match r.teleport {
            Some(_) => split.level_of_point(p).unwrap_or(0),
            None if critter => standing(p),
            None => placed(p),
        };
        if split.reference_level(p).is_some() || r.teleport.is_some() || critter {
            level_map.insert(key.clone(), level);
        }
        if r.flags.deleted {
            continue;
        }
        if let Some(t) = &r.teleport {
            doors.push(HubDoor {
                reference: key.clone(),
                level,
                position: p,
                target_cell: t
                    .cell
                    .as_ref()
                    .map_or(String::new(), |c| c.form.to_string()),
                target_interior: t
                    .cell
                    .as_ref()
                    .is_some_and(|c| matches!(c.location, CellLocation::Interior)),
                partner: Some(t.door.to_string()),
            });
            continue;
        }
        let base = r.base.to_string();
        let kind = match r.base_kind.as_deref() {
            Some("NPC_") if names.contains_key(base.as_str()) && !r.flags.initially_disabled => {
                Some(ContentKind::Person)
            }
            Some("CREA") if !r.flags.initially_disabled => Some(ContentKind::Creature),
            _ => why.get(&key).copied(),
        };
        let Some(kind) = kind else { continue };
        let name = names
            .get(base.as_str())
            .map(|n| (*n).to_owned())
            .or_else(|| r.editor_id.clone())
            .or_else(|| r.base_editor_id.clone())
            .unwrap_or_else(|| key.clone());
        content.push(HubContent {
            reference: key,
            name,
            kind,
            level,
            position: p,
        });
    }
    let interiors: Vec<HubInterior> = others
        .iter()
        .filter(|m| m.interior.is_some())
        .map(|m| HubInterior {
            stem: m.stem.clone(),
            cells: m.cells.iter().map(|c| c.form.to_string()).collect(),
            name: m
                .cells
                .first()
                .and_then(|c| c.name.clone())
                .filter(|n| !n.trim().is_empty()),
            doors: m
                .references
                .iter()
                .filter_map(|r| {
                    let t = r.teleport.as_ref()?;
                    Some(HubInteriorDoor {
                        reference: r.form.to_string(),
                        position: r.transform.position,
                        target_cell: t
                            .cell
                            .as_ref()
                            .map_or(String::new(), |c| c.form.to_string()),
                        target_interior: t
                            .cell
                            .as_ref()
                            .is_some_and(|c| matches!(c.location, CellLocation::Interior)),
                    })
                })
                .collect(),
            people: m
                .references
                .iter()
                .filter(|r| {
                    r.base_kind.as_deref() == Some("NPC_")
                        && names.contains_key(r.base.to_string().as_str())
                })
                .count(),
            quest: m
                .references
                .iter()
                .filter(|r| why.contains_key(&r.form.to_string()))
                .count(),
        })
        .collect();
    let stem = whole.stem.clone();
    let other_stems: BTreeSet<String> = others.iter().map(|m| m.stem.clone()).collect();
    let reserved_labels = reserved_labels(inputs);
    Ok((
        HubInput {
            name: display_name(
                &whole
                    .cells
                    .iter()
                    .map(|c| c.name.as_deref())
                    .collect::<Vec<_>>(),
                &whole
                    .cells
                    .iter()
                    .filter_map(|c| c.editor_id.as_deref())
                    .collect::<Vec<_>>(),
                &interiors
                    .iter()
                    .filter_map(|i| i.name.as_deref())
                    .collect::<Vec<_>>(),
                &stem,
            ),
            stem,
            exterior_cells: whole.cells.iter().map(|c| c.form.to_string()).collect(),
            levels,
            spacing: samples.spacing,
            crossings: HubCrossing::from_split(split),
            doors,
            content,
            landmarks: Vec::new(),
            interiors,
            other_stems,
            reserved_labels,
        },
        level_map,
    ))
}

/// The lookup names the base `data/maps.txt` already holds.
fn reserved_labels(inputs: &Inputs) -> BTreeSet<String> {
    let Ok(bytes) = inputs.f2_file("data/maps.txt") else {
        return BTreeSet::new();
    };
    let mut notes = vault_formats::fallout2::text::Diagnostics::default();
    vault_formats::fallout2::maps::MapsTable::parse(&bytes, &mut notes)
        .map(|t| t.records().filter_map(|r| r.lookup_name.clone()).collect())
        .unwrap_or_default()
}

/// Module notes, step 2: the slicer's hub settings on every painted run of
/// a hub map, and the context runs' own backdrop settings.
pub(super) fn configure(plan: &mut Plan) -> Result<(), ConvertError> {
    for map in &mut plan.maps {
        let Some(h) = &map.hub else { continue };
        let pocket = h.level.is_some();
        for run in &mut map.runs {
            let walkers: Vec<i32> = run
                .slicer_config
                .landmark_walkers
                .iter()
                .flatten()
                .copied()
                .collect();
            if let Some(config) = run.slicer_config.backdrop.as_mut() {
                config.cut_caps = true;
                config.exit_door_twins = true;
                if pocket {
                    config.pocket = Some(map_slicer::Pocket {
                        walkable_hexes: walkers,
                        sealed: true,
                        ..map_slicer::Pocket::default()
                    });
                }
            }
        }
        let Some(own) = map.runs.first() else {
            continue;
        };
        let Some(base) = own.slicer_config.backdrop.clone() else {
            map.context_run = None;
            continue;
        };
        let own_triangles = super::run_triangles(own, &map.cells);
        let Some(settings) = map.backdrop.clone() else {
            continue;
        };
        if let Some(c) = map.context_run.as_mut() {
            let triangles = super::run_triangles(c, &map.cells);
            let mut config = base;
            config.pocket = None;
            config.floorplate = None;
            config.routes = None;
            config.exit_marks = Vec::new();
            if settings.floor_mode == crate::target_b::FloorMode::NavmeshFlat {
                let reference = match c.terrain {
                    Terrain::Land => {
                        crate::backdrop_stage::floor_reference(&triangles, None, Some(&map.sampler))
                    }
                    Terrain::Blank(z) => {
                        crate::backdrop_stage::floor_reference(&triangles, Some(z), None)
                    }
                };
                config.floor_mode = map_slicer::FloorMode::NavmeshFlat(reference);
            }
            let upper = (!own_triangles.is_empty())
                .then(|| {
                    map_slicer::FloorField::from_triangles(
                        &own_triangles,
                        crate::backdrop_stage::FLOOR_FIELD_CELL,
                    )
                })
                .into_iter()
                .collect();
            config.structure = crate::backdrop_stage::structure(&settings, upper);
            if settings.local_floor_cut {
                config.floor_field = match c.terrain {
                    Terrain::Land => Some(crate::backdrop_stage::ground_field(
                        &triangles,
                        &map.sampler,
                        &map.window,
                    )),
                    Terrain::Blank(z) => {
                        crate::backdrop_stage::floor_field(&settings, &triangles, Some(z))
                    }
                };
            }
            c.slicer_config.backdrop = Some(config);
        }
    }
    Ok(())
}

/// Most hex steps a ladder spans between its two inset landings.
pub(super) const LADDER_MAX_HEXES: u32 = 16;
/// Hex steps a ladder's landing keeps from the other side's walkable
/// ground, so its arrival is sought on the right side.
pub(super) const LADDER_INSET: u32 = 3;

/// Hex steps from `seeds` over the whole grid (walls ignored), at most
/// `limit`; `u32::MAX` beyond.
fn steps_from(seeds: impl IntoIterator<Item = i32>, limit: u32) -> Vec<u32> {
    let mut d = vec![u32::MAX; map_builder::walk::HEXES];
    let mut queue = std::collections::VecDeque::new();
    for h in seeds {
        if let Some(slot) = usize::try_from(h).ok().and_then(|i| d.get_mut(i))
            && *slot == u32::MAX
        {
            *slot = 0;
            queue.push_back(h);
        }
    }
    while let Some(h) = queue.pop_front() {
        let next = d[h as usize] + 1;
        if next > limit {
            continue;
        }
        for n in map_builder::walk::neighbours(h) {
            if d[n as usize] == u32::MAX {
                d[n as usize] = next;
                queue.push_back(n);
            }
        }
    }
    d
}

/// The connected parts of `open` (hex neighbours), each hex's part.
fn parts_of(open: &[bool]) -> Vec<Option<usize>> {
    let mut part = vec![None; open.len()];
    let mut next = 0usize;
    for start in 0..open.len() {
        if !open[start] || part[start].is_some() {
            continue;
        }
        part[start] = Some(next);
        let mut stack = vec![start as i32];
        while let Some(h) = stack.pop() {
            for n in map_builder::walk::neighbours(h) {
                let i = n as usize;
                if open[i] && part[i].is_none() {
                    part[i] = Some(next);
                    stack.push(n);
                }
            }
        }
        next += 1;
    }
    part
}

/// One ladder: the landings' hexes on the entrance's part and on the
/// perch, when the perch lies within reach ([`LADDER_MAX_HEXES`]).
pub(super) fn ladder_between(
    part: &[Option<usize>],
    main: usize,
    perch: usize,
) -> Option<(i32, i32, u32)> {
    let hexes = |id: usize| {
        part.iter()
            .enumerate()
            .filter(move |(_, p)| **p == Some(id))
            .map(|(h, _)| h as i32)
    };
    let reach = LADDER_MAX_HEXES + 2 * LADDER_INSET;
    let from_main = steps_from(hexes(main), reach);
    // The perch's landing: its hex nearest the entrance's part at least the
    // inset away (else its farthest), ties by hex.
    let deep = |d: u32| d >= LADDER_INSET;
    let b = hexes(perch)
        .filter(|h| from_main[*h as usize] != u32::MAX)
        .min_by_key(|h| {
            let d = from_main[*h as usize];
            (!deep(d), if deep(d) { d } else { u32::MAX - d }, *h)
        })?;
    let from_perch = steps_from(hexes(perch), reach);
    let from_b = steps_from([b], reach);
    let a = hexes(main)
        .filter(|h| from_b[*h as usize] != u32::MAX)
        .min_by_key(|h| {
            let d = from_perch[*h as usize];
            (!deep(d), from_b[*h as usize], *h)
        })?;
    let length = from_b[a as usize];
    (length <= reach).then_some((a, b, length))
}

/// What [`joins`] decided.
#[derive(Default)]
pub(super) struct Joins {
    pub(super) stairs: Vec<map_builder::StairLink>,
    pub(super) notes: Vec<String>,
    /// People moved to the pocket below: reference and its new level.
    pub(super) moved: Vec<(String, u8)>,
    /// Per pocket level, its walkable samples on the ground its entrance
    /// reaches (its part and the laddered ones): the town picture's region.
    pub(super) reached: BTreeMap<u8, Vec<[f64; 2]>>,
}

/// One pocket's walkable parts for [`joins`].
struct Ground {
    m: usize,
    level: u8,
    frame: map_builder::walk::Frame,
    part: Vec<Option<usize>>,
    joined: BTreeSet<usize>,
}

impl Ground {
    /// The part at or next to `hex` (two steps at most), nearest first.
    fn near(&self, hex: i32) -> Option<usize> {
        let d = steps_from([hex], 2);
        (0..map_builder::walk::HEXES)
            .filter(|h| d[*h] != u32::MAX)
            .filter_map(|h| self.part[h].map(|p| (d[h], h, p)))
            .min()
            .map(|(_, _, p)| p)
    }
}

/// The hub's join rules over the sliced pockets (contracts 12.6, "Joins").
///
/// - **Ladders to perches.** On a pocket, a walkable part the entrance's
///   part does not reach that holds hub content (a named person, a quest
///   or script object) or a door into a built interior or out of the hub
///   gets a ladder, a pair of exit grids on this map, between the nearest
///   landings of the two parts within [`LADDER_MAX_HEXES`]: on a single
///   level the source's way there (down a ramp and up another) is gone.
/// - **People under their perch.** A named person on a perch no ladder
///   reaches is moved to the nearest built pocket below whose joined
///   ground holds its place (it stands right under its perch there).
///
/// The walkable set is the levels pass's walkers less the painted walls,
/// the slicer's blocked hexes and what lies outside the camera box.
pub(super) fn joins(plan: &Plan) -> Result<Joins, ConvertError> {
    let mut out = Joins::default();
    let Some(state) = &plan.hub else {
        return Ok(out);
    };
    let mut grounds: Vec<Ground> = Vec::new();
    let mut stranded: Vec<(String, String, u8, [f32; 3])> = Vec::new();
    for (m, map) in plan.maps.iter().enumerate() {
        let Some(level) = map.hub.as_ref().and_then(|h| h.level) else {
            continue;
        };
        let Some(run) = map.runs.first() else {
            continue;
        };
        let Some(sliced) = run.sliced.as_ref() else {
            continue;
        };
        let frame = map_builder::walk::Frame::new(&map.window, &map.projection).map_err(stage)?;
        let mut open = vec![false; map_builder::walk::HEXES];
        let walkers: Vec<i32> = match &run.slicer_config.landmark_walkers {
            Some(w) => w.iter().copied().collect(),
            None => run.slicer_config.open_hexes.iter().copied().collect(),
        };
        for h in walkers {
            if let Some(slot) = usize::try_from(h).ok().and_then(|i| open.get_mut(i))
                && (!map.build_options.view_box_only || map_builder::inside_view_border(h))
            {
                *slot = true;
            }
        }
        let before = parts_of(&open);
        let walls = sliced
            .backdrop
            .iter()
            .flat_map(|b| b.wall_hexes.iter())
            .chain(sliced.blocked_hexes.iter());
        for h in walls {
            if let Some(slot) = usize::try_from(*h).ok().and_then(|i| open.get_mut(i)) {
                *slot = false;
            }
        }
        let mut ground = Ground {
            m,
            level,
            frame,
            part: parts_of(&open),
            joined: BTreeSet::new(),
        };
        let entrance = map
            .build_options
            .entrance_near
            .and_then(|[x, y]| ground.frame.hex_of_source(f64::from(x), f64::from(y)));
        let Some(main) = entrance.and_then(|h| {
            let d = steps_from([h], 12);
            (0..map_builder::walk::HEXES)
                .filter(|i| d[*i] != u32::MAX)
                .filter_map(|i| ground.part[i].map(|p| (d[i], i, p)))
                .min()
                .map(|(_, _, p)| p)
        }) else {
            continue;
        };
        ground.joined.insert(main);
        let position: BTreeMap<String, [f32; 3]> = map
            .references
            .iter()
            .map(|r| (r.form.to_string(), r.transform.position))
            .collect();
        let mut targets: Vec<(String, String, bool)> = state
            .plan
            .content
            .iter()
            .filter(|c| c.pocket.as_deref() == Some(map.stem.as_str()))
            .filter(|c| c.kind != ContentKind::Creature)
            .map(|c| {
                (
                    c.reference.clone(),
                    c.name.clone(),
                    c.kind == ContentKind::Person,
                )
            })
            .collect();
        targets.extend(
            state
                .plan
                .doors
                .iter()
                .filter(|d| d.level == level)
                .filter(|d| {
                    matches!(
                        d.fate,
                        map_builder::hub::DoorFate::Interior(_)
                            | map_builder::hub::DoorFate::Portal
                    )
                })
                .map(|d| (d.reference.clone(), format!("door {}", d.reference), false)),
        );
        for (reference, name, person) in targets {
            let Some(p) = position.get(&reference).copied() else {
                continue;
            };
            let Some(hex) = ground.frame.hex_of_source(f64::from(p[0]), f64::from(p[1])) else {
                continue;
            };
            let Some(perch) = ground.near(hex) else {
                continue;
            };
            if ground.joined.contains(&perch) {
                continue;
            }
            match ladder_between(&ground.part, main, perch) {
                Some((a, b, length)) => {
                    ground.joined.insert(perch);
                    let point = |h: i32| -> [f32; 3] {
                        let t = ground.frame.hex_centre_tile(h).unwrap_or([0.0, 0.0]);
                        let q = ground.frame.source_of_tile(t);
                        [q[0] as f32, q[1] as f32, 0.0]
                    };
                    let landing = |h: i32| map_builder::Landing {
                        map: m,
                        elevation: 0,
                        point: point(h),
                    };
                    out.stairs.push(map_builder::StairLink {
                        label: format!("hub ladder {} to {name}", map.stem),
                        ends: [landing(a), landing(b)],
                    });
                    out.notes.push(format!(
                        "`{}`: a ladder to {name} from hex {a} to hex {b} ({length} steps)",
                        map.stem
                    ));
                }
                None => {
                    // Whether the levels pass joined them before the
                    // painted walls and blocked hexes went in.
                    let joined_before = entrance
                        .and_then(|e| before[e as usize])
                        .zip(before[hex as usize])
                        .is_some_and(|(a, b)| a == b);
                    out.notes.push(format!(
                        "`{}`: {name} (hex {hex}) stands on ground the entrance does not reach, \
                         more than {} steps from it: no ladder ({})",
                        map.stem,
                        LADDER_MAX_HEXES + 2 * LADDER_INSET,
                        if joined_before {
                            "the levels pass joins them; the painted walls or blocked hexes cut it"
                        } else {
                            "apart in the levels pass too"
                        }
                    ));
                    if person {
                        stranded.push((reference, name, level, p));
                    }
                }
            }
        }
        if let Some(samples) = state.samples.get(&level) {
            let kept: Vec<[f64; 2]> = samples
                .iter()
                .filter(|p| {
                    ground
                        .frame
                        .hex_of_source(p[0], p[1])
                        .and_then(|h| ground.near(h))
                        .is_some_and(|part| ground.joined.contains(&part))
                })
                .copied()
                .collect();
            out.reached.insert(level, kept);
        }
        grounds.push(ground);
    }
    // People under their perch.
    for (reference, name, level, p) in stranded {
        let below = grounds
            .iter()
            .filter(|g| g.level < level)
            .max_by_key(|g| g.level)
            .filter(|g| {
                g.frame
                    .hex_of_source(f64::from(p[0]), f64::from(p[1]))
                    .and_then(|h| g.near(h))
                    .is_some_and(|part| g.joined.contains(&part))
            });
        match below {
            Some(g) => {
                out.notes.push(format!(
                    "{name}: moved to `{}` (level {}), where its place is reached: it stands \
                     under its perch",
                    plan.maps[g.m].stem, g.level
                ));
                out.moved.push((reference, g.level));
            }
            None => out.notes.push(format!(
                "{name}: no pocket below reaches its place either; left on its perch"
            )),
        }
    }
    Ok(out)
}

/// Applies [`Joins::moved`]: the plan's owners and content, every hub
/// map's levels and every pocket's build.
pub(super) fn apply_moves(plan: &mut Plan, moved: &[(String, u8)]) {
    let Some(state) = plan.hub.as_mut() else {
        return;
    };
    if moved.is_empty() {
        return;
    }
    let stem_of: BTreeMap<u8, String> = state
        .plan
        .pockets
        .iter()
        .map(|p| (p.level, p.stem.clone()))
        .collect();
    for (reference, level) in moved {
        state.plan.owner.insert(reference.clone(), *level);
        for c in state
            .plan
            .content
            .iter_mut()
            .filter(|c| &c.reference == reference)
        {
            c.level = *level;
            c.pocket = stem_of.get(level).cloned();
        }
    }
    let mut levels: Option<Arc<BTreeMap<String, u8>>> = None;
    for map in &mut plan.maps {
        let Some(h) = map.hub.as_mut() else { continue };
        let next = levels.get_or_insert_with(|| {
            let mut l = (*h.levels).clone();
            for (reference, level) in moved {
                l.insert(reference.clone(), *level);
            }
            Arc::new(l)
        });
        h.levels = next.clone();
        if let Some(level) = h.level {
            map.build_options.hub = state.plan.pocket_build(level);
        }
    }
}

/// Every exit grid of a built map by elevation (module notes, step 3):
/// town-map exits, door and stair links, stub exits.
pub(super) fn exit_marks(
    built: &map_builder::BuiltMap,
) -> BTreeMap<u8, Vec<foundry_render::ExitMark>> {
    let mut out: BTreeMap<u8, Vec<foundry_render::ExitMark>> = BTreeMap::new();
    let mut push = |e: u8, hexes: &[i32], kind: foundry_render::ExitKind| {
        if !hexes.is_empty() {
            out.entry(e).or_default().push(foundry_render::ExitMark {
                hexes: hexes.to_vec(),
                kind,
            });
        }
    };
    for l in &built.links {
        push(l.elevation, &l.grid_hexes, foundry_render::ExitKind::Map);
    }
    for x in &built.report.exits {
        let e = built
            .objects
            .iter()
            .find(|o| o.reference == x.door)
            .map_or(built.entrance_elevation, |o| o.elevation);
        push(e, &x.grid_hexes, foundry_render::ExitKind::Map);
    }
    if let Some(h) = &built.hub {
        for x in &h.town_exits {
            push(x.elevation, &x.grid_hexes, foundry_render::ExitKind::Town);
        }
    }
    out
}

/// Stamps `stamp` into `planes` (module notes, step 3): every painted
/// pixel when `floor_only` is off (a ground image, an under-floor plane),
/// else the floor pixels (depth 0). Returns the pixels changed.
pub(super) fn stamp(
    planes: &mut backdrop::Planes,
    stamp: &foundry_render::ExitStamp,
    palette: &PaletteMap,
    floor_only: bool,
) -> u64 {
    let w = planes.width as usize;
    let mut changed = 0u64;
    let mut memo: BTreeMap<(u8, [u8; 3]), u8> = BTreeMap::new();
    for at in 0..planes.colour.len() {
        let c = planes.colour[at];
        if c == 0 || (floor_only && planes.depth.get(at).copied().unwrap_or(0) != 0) {
            continue;
        }
        let point = [
            planes.origin[0] + (at % w) as i32,
            planes.origin[1] + (at / w) as i32,
        ];
        let Some(rgb) = stamp.apply_rgb(palette.colour(c), point) else {
            continue;
        };
        let index = *memo.entry((c, rgb)).or_insert_with(|| {
            let n = palette.nearest(rgb);
            if n == 0 { c } else { n }
        });
        if index != c {
            planes.colour[at] = index;
            changed += 1;
        }
    }
    changed
}

/// The textures of the MIR for the town picture.
struct Textures<'a> {
    mir: &'a Mir,
    cache: std::cell::RefCell<BTreeMap<String, Option<Texture>>>,
}

impl TextureSource for Textures<'_> {
    fn texture(&self, path: &str) -> Option<std::borrow::Cow<'_, Texture>> {
        let mut cache = self.cache.borrow_mut();
        let slot = cache.entry(path.to_owned()).or_insert_with(|| {
            let hash = self.mir.texture_hash(path)?;
            let image = self.mir.texture(hash).ok()?;
            Some(Texture {
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            })
        });
        slot.clone().map(std::borrow::Cow::Owned)
    }
}

/// A piece's plan box (`x0, y0, x1, y1`) and its height.
fn plan_box(mesh: &nif::StaticMesh, m: &[[f32; 4]; 3]) -> ([f32; 4], f32) {
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut z = [f32::INFINITY, f32::NEG_INFINITY];
    for prim in &mesh.primitives {
        for v in &prim.positions {
            let q = [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3]);
            b = [
                b[0].min(q[0]),
                b[1].min(q[1]),
                b[2].max(q[0]),
                b[3].max(q[1]),
            ];
            z = [z[0].min(q[2]), z[1].max(q[2])];
        }
    }
    (b, z[1] - z[0])
}

/// The structures holding a door at `p` (the outline rule): pieces taller
/// than [`HOLDER_MIN_HEIGHT`] whose plan box, grown by
/// [`HOLDER_REACH`], holds the door, smaller than [`HOLDER_MAX_SIDE`]
/// across (not the ground or a wall around the whole town).
pub(super) fn holders(boxes: &[([f32; 4], f32, u32)], p: [f32; 3]) -> Vec<u32> {
    boxes
        .iter()
        .filter(|(b, height, _)| {
            *height > HOLDER_MIN_HEIGHT
                && (b[2] - b[0]) < HOLDER_MAX_SIDE
                && (b[3] - b[1]) < HOLDER_MAX_SIDE
                && p[0] >= b[0] - HOLDER_REACH
                && p[0] <= b[2] + HOLDER_REACH
                && p[1] >= b[1] - HOLDER_REACH
                && p[1] <= b[3] + HOLDER_REACH
        })
        .map(|(_, _, id)| *id)
        .collect()
}

/// [`holders`]' least height, reach and largest side, source units.
pub(super) const HOLDER_MIN_HEIGHT: f32 = 150.0;
pub(super) const HOLDER_REACH: f32 = 48.0;
pub(super) const HOLDER_MAX_SIDE: f32 = 1400.0;

/// The region the town picture frames (the region rule): the bounding box
/// of the walkable samples of every built pocket's level, grown to hold
/// the plan boxes of the outlined structures, plus [`REGION_MARGIN`].
pub(super) fn town_region(
    samples: &[&[[f64; 2]]],
    structures: &[[f32; 4]],
    margin: f32,
) -> Option<[f32; 4]> {
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for p in samples.iter().flat_map(|s| s.iter()) {
        let (x, y) = (p[0] as f32, p[1] as f32);
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    if !b[0].is_finite() {
        return None;
    }
    for s in structures {
        b = [
            b[0].min(s[0]),
            b[1].min(s[1]),
            b[2].max(s[2]),
            b[3].max(s[3]),
        ];
    }
    Some([b[0] - margin, b[1] - margin, b[2] + margin, b[3] + margin])
}

/// The marker anchor (`city.txt` x, y) whose triangle's middle lies on
/// picture pixel `px` (of the 450 by 442 picture). The anchor is on the
/// picture, which the engine copies to window (20, 20) and shows through
/// its frame's hole from column 2 and row 1, so pixel `px` is window
/// `px + (22, 21)`; the 25 by 13 triangle is drawn at window anchor +
/// (20, 20) + (12, 6), its middle at anchor + (44, 32).
pub(super) fn marker_anchor(px: [f32; 2]) -> [i32; 2] {
    let window = [
        f64::from(px[0]) + 20.0 + f64::from(emit::townmap::VISIBLE_ORIGIN[0]),
        f64::from(px[1]) + 20.0 + f64::from(emit::townmap::VISIBLE_ORIGIN[1]),
    ];
    [
        ((window[0] - 44.0).round() as i32).clamp(0, emit::city::MAX_MARKER),
        ((window[1] - 32.0).round() as i32).clamp(0, emit::city::MAX_MARKER),
    ]
}

/// The town picture (module notes, step 4) with its markers at the
/// report's entrances, and the report lines.
fn town_picture(
    mir: &Mir,
    state: &HubState,
    report: &HubReport,
    palette_map: &PaletteMap,
) -> Result<(TownMap, Vec<String>), ConvertError> {
    let mut meshes: BTreeMap<String, Option<nif::StaticMesh>> = BTreeMap::new();
    let mut placed: Vec<(String, [[f32; 4]; 3], u32)> = Vec::new();
    for (k, r) in state.references.iter().enumerate() {
        if r.flags.deleted || r.flags.initially_disabled || r.trigger_volume {
            continue;
        }
        if !PICTURE_KINDS.contains(&r.base_kind.as_deref().unwrap_or("")) {
            continue;
        }
        let model = r.model.as_deref().unwrap_or("").to_ascii_lowercase();
        if model.contains("marker") || model.contains("effects\\") || model.contains("fx") {
            continue;
        }
        let Some(hash) = &r.mesh else { continue };
        meshes
            .entry(hash.clone())
            .or_insert_with(|| mir.mesh(hash).ok());
        placed.push((hash.clone(), r.transform.matrix(), k as u32));
    }
    let pieces: Vec<TownPiece<'_>> = placed
        .iter()
        .filter_map(|(hash, m, id)| {
            meshes
                .get(hash)
                .and_then(|m| m.as_ref())
                .map(|mesh| TownPiece {
                    mesh,
                    transform: *m,
                    structure: *id,
                    two_sided: false,
                    alpha_cutoff: Some(0.3),
                })
        })
        .collect();
    let boxes: Vec<([f32; 4], f32, u32)> = pieces
        .iter()
        .map(|p| {
            let (b, h) = plan_box(p.mesh, &p.transform);
            (b, h, p.structure)
        })
        .collect();
    // Outlines: only the structures holding an interior's entrance.
    let mut outlined: Vec<[f32; 4]> = Vec::new();
    let entrances: Vec<TownEntrance> = report
        .entrances
        .iter()
        .map(|e| {
            let anchor = [e.anchor[0] as f32, e.anchor[1] as f32, e.anchor[2] as f32];
            let interior = state
                .plan
                .entrances
                .iter()
                .find(|p| p.label == e.label)
                .is_some_and(|p| p.kind == EntranceKind::Interior);
            let ids = if interior {
                holders(&boxes, anchor)
            } else {
                Vec::new()
            };
            for id in &ids {
                if let Some((b, _, _)) = boxes.iter().find(|(_, _, i)| i == id) {
                    outlined.push(*b);
                }
            }
            TownEntrance {
                anchor,
                outline: if ids.is_empty() {
                    EntranceOutline::None
                } else {
                    EntranceOutline::Structures(ids)
                },
            }
        })
        .collect();
    // The region: the ground each pocket's entrance reaches (all of its
    // level's samples when the joins found none).
    let built: BTreeSet<u8> = state.plan.pockets.iter().map(|p| p.level).collect();
    let samples: Vec<&[[f64; 2]]> = state
        .samples
        .iter()
        .filter(|(l, _)| built.contains(l))
        .map(|(l, s)| {
            state
                .reached
                .get(l)
                .filter(|r| !r.is_empty())
                .map_or(s.as_slice(), Vec::as_slice)
        })
        .collect();
    let b = town_region(&samples, &outlined, REGION_MARGIN.max(state.spacing as f32))
        .ok_or_else(|| stage("hub: no walkable ground for the town picture"))?;
    let region = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]];
    // Markers at least a triangle's width apart (the engine's is 25 by 13),
    // moved up to 40 pixels: entrances arrived at through one door (a
    // market and the decks under it) would otherwise sit on each other.
    let options = TownMapOptions {
        marker_spacing_px: MARKER_SPACING_PX,
        marker_max_shift_px: MARKER_MAX_SHIFT_PX,
        ..TownMapOptions::default()
    };
    let reach = options.land_context;
    let land = map_terrain::land_raster(
        &map_terrain::MirLand {
            mir,
            worldspace: &state.worldspace,
        },
        &state.window,
        &state.sampler,
        &state.projection,
        &state.calibration,
        &state.tone,
        [b[0] - reach, b[1] - reach, b[2] + reach, b[3] + reach],
        128.0,
    )
    .ok();
    let textures = Textures {
        mir,
        cache: Default::default(),
    };
    let town = map_slicer::townmap::render_town_map(
        &TownMapInput {
            pieces: &pieces,
            land: land.as_ref(),
            region: &region,
            entrances: &entrances,
            textures: &textures,
        },
        palette_map,
        &options,
    )
    .map_err(|e| stage(format!("hub: town picture: {e}")))?;
    let mut lines = vec![format!(
        "town picture: {} pieces, region {:.0} by {:.0} units (the walkable ground the \
         entrances of {} pockets reach and {} outlined structures, {:.0} units around), land {}",
        pieces.len(),
        b[2] - b[0],
        b[3] - b[1],
        built.len(),
        outlined.len(),
        REGION_MARGIN.max(state.spacing as f32),
        if land.is_some() { "drawn" } else { "none" }
    )];
    lines.push(town.stats.to_markdown(&town.transform));
    Ok((town, lines))
}

/// What [`finish`] wrote.
pub(super) struct Finished {
    pub(super) report: HubReport,
    pub(super) lines: Vec<String>,
    pub(super) picture: Option<(TownMap, String)>,
}

/// Module notes, step 4.
pub(super) fn finish(
    inputs: &Inputs,
    mir: &Mir,
    plan: &Plan,
    built: &mut map_builder::BuiltLayer,
    palette_map: &PaletteMap,
) -> Result<Finished, ConvertError> {
    let fail = |m: String| stage(format!("hub: {m}"));
    let state = plan
        .hub
        .as_ref()
        .ok_or_else(|| fail("no hub plan".into()))?;
    let mut report = state.plan.finish(&built.maps);
    let mut lines = state.lines.clone();
    // Lookup names: unique across the table, then set.
    let maps_path = "data/maps.txt";
    let maps_txt = built
        .layer
        .files()
        .get(maps_path)
        .cloned()
        .ok_or_else(|| fail("the layer has no data/maps.txt".into()))?;
    let wanted: BTreeMap<u32, String> = report
        .entrances
        .iter()
        .map(|e| (e.map_number, e.label.clone()))
        .collect();
    let names = emit::maps_table::unique_lookup_names(&maps_txt, &wanted).map_err(stage)?;
    let maps_txt = emit::maps_table::set_lookup_names(&maps_txt, &names).map_err(stage)?;
    built
        .layer
        .insert(maps_path, maps_txt.clone())
        .map_err(stage)?;
    for e in &mut report.entrances {
        if let Some(n) = names.get(&e.map_number)
            && *n != e.label
        {
            lines.push(format!("label \"{}\" made unique as \"{n}\"", e.label));
            e.label = n.clone();
        }
    }
    // The start map must be an entrance: else the engine starts in area 0.
    let start = built
        .maps
        .first()
        .map(|m| m.file.clone())
        .ok_or_else(|| fail("no map".into()))?;
    if !report.entrances.iter().any(|e| e.file == start) {
        return Err(fail(format!(
            "no entrance names the start map {start}: the engine would put the party in area 0"
        )));
    }
    // The town picture.
    let (town, picture_lines) = town_picture(mir, state, &report, palette_map)?;
    lines.extend(picture_lines);
    let code: String = state
        .stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .take(5)
        .collect();
    let base_list = inputs.f2_file(emit::townmap::INTERFACE_LIST)?;
    let fill = town.indexed.first().copied().unwrap_or(0);
    let picture =
        emit::townmap::add_town_picture(&mut built.layer, &base_list, &code, &town.indexed, fill)
            .map_err(stage)?;
    lines.push(format!(
        "town picture `{}` ({} by {}), interface row {}",
        picture.path,
        emit::townmap::PICTURE_SIZE[0],
        emit::townmap::PICTURE_SIZE[1],
        picture.row
    ));
    // The city.
    let entrances: Vec<emit::city::HubEntrance> = report
        .entrances
        .iter()
        .zip(&town.markers)
        .map(|(e, m)| {
            let [x, y] = marker_anchor(m.placed_px);
            emit::city::HubEntrance {
                known: true,
                x,
                y,
                lookup_name: e.label.clone(),
                elevation: i32::from(e.elevation),
                hex: e.hex,
                orientation: i32::from(e.orientation),
            }
        })
        .collect();
    let city_base = inputs.f2_file(emit::city::CITY_PATH)?;
    let worldmap = inputs.f2_file("data/worldmap.txt")?;
    let world = emit::city::world_size(&worldmap, &maps_txt).map_err(stage)?;
    let city = emit::city::write_city(
        &city_base,
        &maps_txt,
        &emit::city::HubCity {
            name: state.name.clone(),
            world_pos: None,
            size: vault_formats::fallout2::city::AreaSize::Medium,
            picture_row: Some(picture.row),
            entrances: entrances.clone(),
        },
        &emit::city::CityOptions {
            world,
            ..emit::city::CityOptions::default()
        },
    )
    .map_err(stage)?;
    built
        .layer
        .insert(emit::city::CITY_PATH, city.bytes.clone())
        .map_err(stage)?;
    built.layer.set_hub(city.area, world);
    lines.push(format!(
        "city: `[Area {}]` \"{}\" at world ({}, {}) of {} by {}; {} base areas hidden; {} \
         entrances",
        city.area,
        state.name,
        city.world_pos[0],
        city.world_pos[1],
        world[0],
        world[1],
        city.hidden.len(),
        entrances.len()
    ));
    for ((k, e), (h, m)) in report
        .entrances
        .iter()
        .enumerate()
        .zip(entrances.iter().zip(&town.markers))
    {
        let width =
            emit::townmap::label_width(&inputs.f2_file(emit::townmap::LABEL_FONT_FILE)?, &e.label)
                .unwrap_or(0);
        lines.push(format!(
            "entrance {k}: \"{}\" ({width} px) -> `{}` elevation {} hex {} facing {}; marker \
             anchor ({}, {}), picture ({:.0}, {:.0}){}",
            e.label,
            e.file,
            e.elevation,
            e.hex,
            e.orientation,
            h.x,
            h.y,
            m.placed_px[0],
            m.placed_px[1],
            if m.shift_px > 0.5 {
                format!(
                    ", moved {:.1} px from ({:.0}, {:.0})",
                    m.shift_px, m.true_px[0], m.true_px[1]
                )
            } else {
                String::new()
            }
        ));
    }
    Ok(Finished {
        report,
        lines,
        picture: Some((town, code)),
    })
}

/// `hub-report.md` (also appended to `map-report.md`): the plan's lines,
/// [`HubReport::to_markdown`], per hub map what the slicer's hub rules
/// and the exit stamp did, and the town picture and city lines.
/// `exit_stamps` is per painted map of the plan (in order) the pixels
/// each elevation's exit grids stamped.
pub(super) fn report_text(
    plan: &Plan,
    built: &map_builder::BuiltLayer,
    done: &Finished,
    exit_stamps: &[Vec<(u8, u64)>],
) -> String {
    let mut out = String::new();
    let name = plan.hub.as_ref().map_or("?", |h| h.name.as_str());
    out.push_str(&format!("# Town-map hub: {name}\n\n"));
    for line in done
        .lines
        .iter()
        .take_while(|l| !l.starts_with("town picture"))
    {
        out.push_str(&format!("- {line}\n"));
    }
    out.push('\n');
    out.push_str(&done.report.to_markdown());
    out.push_str("\n## Hub maps as painted\n\n");
    let painted: Vec<usize> = plan
        .maps
        .iter()
        .enumerate()
        .filter(|(_, m)| m.backdrop.is_some())
        .map(|(k, _)| k)
        .collect();
    for (m, map) in plan.maps.iter().enumerate() {
        let Some(h) = &map.hub else { continue };
        let what = match h.level {
            Some(l) => format!("pocket of level {l}"),
            None => "interior".to_owned(),
        };
        let file = built.maps.get(m).map_or("?", |b| b.file.as_str());
        out.push_str(&format!("### `{}` ({what}, `{file}`)\n\n", map.stem));
        let town = built.maps.get(m).and_then(|b| b.hub.as_ref());
        if let Some(t) = town {
            out.push_str(&format!(
                "- town-map exits: {} ({} grid hexes)\n",
                t.town_exits.len(),
                t.town_exits
                    .iter()
                    .map(|x| x.grid_hexes.len())
                    .sum::<usize>()
            ));
            if let Some((e, hex, facing)) = t.entrance {
                out.push_str(&format!(
                    "- entrance: elevation {e} hex {hex} facing {facing}\n"
                ));
            }
            if !t.dropped.is_empty() {
                out.push_str(&format!(
                    "- left off (other levels own them): {}\n",
                    t.dropped.len()
                ));
            }
        }
        for l in built
            .maps
            .get(m)
            .map(|b| b.links.as_slice())
            .unwrap_or_default()
        {
            out.push_str(&format!(
                "- `{}` elevation {}: link {}: grids {:?} -> `{}` elevation {} hex {}\n",
                map.stem, l.elevation, l.from, l.grid_hexes, l.to_file, l.to_elevation, l.to_hex
            ));
        }
        if let Some(k) = painted.iter().position(|p| *p == m)
            && let Some(stamps) = exit_stamps.get(k)
        {
            for (e, n) in stamps {
                out.push_str(&format!(
                    "- elevation {e}: exit grids stamped into {n} floor pixels\n"
                ));
            }
        }
        for run in &map.runs {
            let Some(stats) = run.sliced.as_ref().and_then(|s| s.backdrop.as_ref()) else {
                continue;
            };
            let st = &stats.stats;
            if let Some(p) = &st.pocket {
                out.push_str(&format!("- {}: {}", run.label, p.to_markdown()));
            }
            out.push_str(&format!(
                "- {}: cut caps on {} references ({} lip pixels); exit doors: {}\n",
                run.label,
                st.capped_references,
                st.cap_pixels,
                if st.door_twins.is_empty() {
                    "none bare".to_owned()
                } else {
                    st.door_twins
                        .iter()
                        .map(|d| {
                            format!(
                                "{} {:?}{}",
                                d.door,
                                d.outcome,
                                d.twin
                                    .as_ref()
                                    .map_or(String::new(), |t| format!(" (twin {t})"))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ));
        }
        if let Some(c) = &map.context_run {
            out.push_str(&format!(
                "- {}: the dimmed lower context ({})\n",
                c.label, c.what
            ));
        }
        out.push('\n');
    }
    out.push_str("## Town picture and city\n\n");
    for line in done
        .lines
        .iter()
        .skip_while(|l| !l.starts_with("town picture"))
    {
        out.push_str(&format!("- {line}\n"));
    }
    out
}

/// The town picture at 1x and enlarged three times with each marker's
/// triangle drawn where the engine draws it, as PNGs.
pub(super) fn picture_pngs(
    town: &TownMap,
    palette: &vault_formats::Palette,
) -> Result<(Vec<u8>, Vec<u8>), ConvertError> {
    let rgba = quantize::to_rgba(&town.indexed, palette);
    let one = foundry_gallery::encode_png(&rgba, town.width, town.height).map_err(stage)?;
    let (w, h) = (town.width as usize, town.height as usize);
    let mut big = vec![0u8; w * h * 9 * 4];
    for y in 0..h * 3 {
        for x in 0..w * 3 {
            let s = ((y / 3) * w + x / 3) * 4;
            let d = (y * w * 3 + x) * 4;
            big[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    let (w3, h3) = (w as i64 * 3, h as i64 * 3);
    let mut put = |px: i64, py: i64, c: [u8; 3]| {
        if px >= 0 && py >= 0 && px < w3 && py < h3 {
            let d = ((py * w3 + px) * 4) as usize;
            big[d..d + 3].copy_from_slice(&c);
        }
    };
    for m in &town.markers {
        // The engine's 25 by 13 triangle, centred on the placed point,
        // pointing down, outlined.
        let (cx, cy) = (m.placed_px[0] * 3.0, m.placed_px[1] * 3.0);
        for row in 0..39i64 {
            let half = ((39 - row) as f32 * 37.0 / 39.0 / 2.0) as i64;
            for col in -half..=half {
                if row < 3 || col.abs() >= half - 2 {
                    put(cx as i64 + col, cy as i64 - 19 + row, [40, 255, 40]);
                }
            }
        }
    }
    let three =
        foundry_gallery::encode_png(&big, town.width * 3, town.height * 3).map_err(stage)?;
    Ok((one, three))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_holds_every_pocket_and_the_outlined_structures() {
        let ground: Vec<[f64; 2]> = vec![[0.0, 0.0], [1000.0, 500.0]];
        let deck: Vec<[f64; 2]> = vec![[-200.0, 100.0], [300.0, 1200.0]];
        let shop = [900.0, 400.0, 1500.0, 700.0];
        let b = town_region(&[&ground, &deck], &[shop], 96.0).unwrap();
        assert_eq!(b, [-296.0, -96.0, 1596.0, 1296.0]);
        // Nothing walkable: no region.
        assert_eq!(town_region(&[], &[shop], 96.0), None);
        // A structure inside the ground adds nothing.
        let b2 = town_region(&[&ground], &[[10.0, 10.0, 20.0, 20.0]], 0.0).unwrap();
        assert_eq!(b2, [0.0, 0.0, 1000.0, 500.0]);
    }

    #[test]
    fn only_tall_buildings_holding_the_door_are_outlined() {
        let boxes = vec![
            // The shop holding the door.
            ([0.0, 0.0, 400.0, 300.0], 400.0, 1),
            // A low fence around it.
            ([-10.0, -10.0, 410.0, 310.0], 80.0, 2),
            // The town wall: around everything, too large.
            ([-5000.0, -5000.0, 5000.0, 5000.0], 900.0, 3),
            // A tall shack far off.
            ([2000.0, 2000.0, 2300.0, 2300.0], 400.0, 4),
            // A tall building whose box just misses the door within reach.
            ([440.0, 0.0, 800.0, 300.0], 300.0, 5),
        ];
        assert_eq!(holders(&boxes, [400.0, 150.0, 0.0]), vec![1, 5]);
        assert_eq!(holders(&boxes, [3000.0, 3000.0, 0.0]), Vec::<u32>::new());
    }

    #[test]
    fn a_perch_near_the_entrance_gets_a_ladder_and_a_far_one_does_not() {
        let grid = vault_formats::HexGrid::default();
        let mut open = vec![false; map_builder::walk::HEXES];
        // The entrance's part: a disc of radius 5 around hex 20100.
        let disc = steps_from([20100], 5);
        // A perch: a disc of radius 4 nine steps away (a wall between).
        let mut far_hex = 20100;
        for _ in 0..12 {
            far_hex = vault_formats::HexGrid::neighbor(far_hex, 1)
                .unwrap()
                .unwrap();
        }
        let perch = steps_from([far_hex], 4);
        for h in 0..map_builder::walk::HEXES {
            open[h] = disc[h] != u32::MAX || perch[h] != u32::MAX;
        }
        let part = parts_of(&open);
        let (main, island) = (part[20100].unwrap(), part[far_hex as usize].unwrap());
        assert_ne!(main, island);
        let (a, b, length) = ladder_between(&part, main, island).unwrap();
        assert_eq!(part[a as usize], Some(main));
        assert_eq!(part[b as usize], Some(island));
        // Each landing keeps the inset from the other part.
        assert!(steps_from([b], 20)[a as usize] == length);
        let from_main = steps_from(
            (0..map_builder::walk::HEXES as i32).filter(|h| part[*h as usize] == Some(main)),
            30,
        );
        assert!(from_main[b as usize] >= LADDER_INSET);
        assert!(grid.hex_center(a).is_ok());
        // A perch beyond the reach gets none.
        let mut open2 = vec![false; map_builder::walk::HEXES];
        let mut very_far = 20100;
        for _ in 0..40 {
            very_far = vault_formats::HexGrid::neighbor(very_far, 1)
                .unwrap()
                .unwrap();
        }
        let perch2 = steps_from([very_far], 2);
        for h in 0..map_builder::walk::HEXES {
            open2[h] = disc[h] != u32::MAX || perch2[h] != u32::MAX;
        }
        let part2 = parts_of(&open2);
        assert_eq!(
            ladder_between(
                &part2,
                part2[20100].unwrap(),
                part2[very_far as usize].unwrap()
            ),
            None
        );
    }

    #[test]
    fn the_hub_is_named_by_its_cells_else_its_interiors() {
        assert_eq!(
            display_name(&[Some("Crater"), Some("Crater"), None], &[], &[], "crt"),
            "Crater"
        );
        assert_eq!(
            display_name(
                &[None],
                &[],
                &["Old Port Market", "Old Port Deck", "Bridge"],
                "port"
            ),
            "Old Port"
        );
        // The cells' editor ids begin with the run-together words.
        assert_eq!(
            display_name(
                &[None, None],
                &["OldPortExterior01", "OldPortExterior02"],
                &["Old Port Market", "Bridge"],
                "port"
            ),
            "Old Port"
        );
        assert_eq!(display_name(&[], &[], &["Bridge"], "port"), "Port");
    }

    #[test]
    fn a_marker_s_triangle_sits_on_its_picture_point() {
        // Picture (0, 0) is window (22, 21); the triangle's middle is the
        // anchor plus (44, 32) in the window.
        assert_eq!(marker_anchor([100.0, 50.0]), [78, 39]);
        let [x, y] = marker_anchor([100.0, 50.0]);
        assert_eq!((x + 44 - 22, y + 32 - 21), (100, 50));
        // Clamped to the table's range.
        assert_eq!(marker_anchor([0.0, 0.0]), [0, 0]);
    }

    #[test]
    fn the_stamp_changes_floor_pixels_of_exit_hexes_only() {
        let palette =
            vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
        let map = PaletteMap::try_new(&palette).unwrap();
        let grid = vault_formats::HexGrid::default();
        let hex = 20100;
        let c = grid.hex_center(hex).unwrap();
        let origin = [c[0] as i32 - 40, c[1] as i32 - 30];
        let (w, h) = (80u32, 60u32);
        let n = (w * h) as usize;
        let mut planes = backdrop::Planes {
            origin,
            width: w,
            height: h,
            colour: vec![120; n],
            depth: vec![0; n],
            fade: vec![0; n],
        };
        // The right half stands upright: never stamped as floor.
        for y in 0..h as usize {
            for x in (w as usize / 2)..w as usize {
                planes.depth[y * w as usize + x] = 9;
            }
        }
        let marks = [foundry_render::ExitMark {
            hexes: vec![hex],
            kind: foundry_render::ExitKind::Town,
        }];
        let s = foundry_render::ExitStamp::new(&marks);
        let mut floor = planes.clone();
        let changed = stamp(&mut floor, &s, &map, true);
        assert!(changed > 0);
        for at in 0..n {
            let point = [
                origin[0] + (at % w as usize) as i32,
                origin[1] + (at / w as usize) as i32,
            ];
            let inside = grid.pick_hex(point) == Some(hex);
            let upright = planes.depth[at] != 0;
            if !inside || upright {
                assert_eq!(floor.colour[at], planes.colour[at], "pixel {at}");
            }
        }
        // Without the floor rule the upright half is stamped too.
        let mut all = planes.clone();
        assert!(stamp(&mut all, &s, &map, false) > changed);
        // No marks: nothing changes.
        let mut none = planes.clone();
        assert_eq!(
            stamp(&mut none, &foundry_render::ExitStamp::new(&[]), &map, false),
            0
        );
        assert_eq!(none, planes);
    }
}
