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
    focus_probe, plan_exterior_with, stage,
};

/// What an upper pocket shows beneath its deck (`[hub_options]
/// below_deck`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BelowDeck {
    /// Everything under the pocket's level as one dimmed depth-0 picture,
    /// uncut and unfiltered (the default).
    #[default]
    Picture,
    /// No world below: the level below as before (cut, filtered, sorted).
    None,
}

/// What a hub does with the levels above its ground (`[hub_options]
/// upper_levels`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpperLevels {
    /// Per hub (the default): [`UpperLevels::Relocate`] when the ground
    /// level holds the way out and little of it lies under another level,
    /// else [`UpperLevels::Pockets`] ([`choose_upper_levels`]).
    #[default]
    Auto,
    /// One pocket per active level; the start is the level holding the way
    /// out, else the most open one ([`start_level`]).
    Pockets,
    /// No upper pockets: the ground pocket alone, the town map straight into
    /// each interior, and the upper levels' people and scripted or quest
    /// objects moved down to the ground pocket ([`relocate_input`]).
    Relocate,
}

/// `upper_levels = "auto"`: the largest share of the ground level's
/// walkable samples lying under another level's walk ([`overhead_share`])
/// that still relocates.
pub(super) const AUTO_MAX_OVERHEAD_SHARE: f64 = 0.3;

/// The share of `level`'s walkable samples that lie under the walk of a
/// higher level: a sample of a higher level within `spacing` in plan.
pub(super) fn overhead_share(input: &HubInput, level: u8, spacing: f64) -> f64 {
    let Some(own) = input.levels.iter().find(|l| l.level == level) else {
        return 0.0;
    };
    if own.samples.is_empty() {
        return 0.0;
    }
    let spacing = spacing.max(1.0);
    let cell = |p: &[f64; 2]| {
        (
            (p[0] / spacing).floor() as i64,
            (p[1] / spacing).floor() as i64,
        )
    };
    let mut above: BTreeMap<(i64, i64), Vec<[f64; 2]>> = BTreeMap::new();
    for l in input.levels.iter().filter(|l| l.level > level) {
        for p in &l.samples {
            above.entry(cell(p)).or_default().push(*p);
        }
    }
    let covered = own
        .samples
        .iter()
        .filter(|p| {
            let (cx, cy) = cell(p);
            (cx - 1..=cx + 1).any(|x| {
                (cy - 1..=cy + 1).any(|y| {
                    above.get(&(x, y)).is_some_and(|ps| {
                        ps.iter()
                            .any(|q| (q[0] - p[0]).hypot(q[1] - p[1]) <= spacing)
                    })
                })
            })
        })
        .count();
    covered as f64 / own.samples.len() as f64
}

/// The level of a hub's way out: a teleport door out of the exterior's
/// cells (the lowest such level), `None` without one.
pub(super) fn way_out_level(input: &HubInput) -> Option<u8> {
    input
        .doors
        .iter()
        .filter(|d| !d.target_interior && !input.exterior_cells.contains(&d.target_cell))
        .map(|d| d.level)
        .min()
}

/// The start level of a hub: the level of its way out, else the most open
/// level large enough to be the town's ground (at least
/// [`START_MIN_SAMPLE_SHARE`] of the largest level's walkable samples; the
/// smallest [`overhead_share`], then the most samples, then the lowest).
pub(super) fn start_level(input: &HubInput, spacing: f64) -> u8 {
    if let Some(l) = way_out_level(input) {
        return l;
    }
    let largest = input
        .levels
        .iter()
        .map(|l| l.samples.len())
        .max()
        .unwrap_or(0);
    input
        .levels
        .iter()
        .filter(|l| {
            !l.samples.is_empty()
                && l.samples.len() as f64 >= START_MIN_SAMPLE_SHARE * largest as f64
        })
        .map(|l| {
            (
                overhead_share(input, l.level, spacing),
                l.samples.len(),
                l.level,
            )
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)))
        .map_or_else(|| ground_level(input), |(_, _, level)| level)
}

/// The least share of the largest level's walkable samples a level needs to
/// be a hub's start without a way out (a landing or a perch is not the
/// town's ground).
pub(super) const START_MIN_SAMPLE_SHARE: f64 = 0.1;

/// `upper_levels = "auto"` decided (contracts 12.6, "Upper levels"):
/// relocate when the ground level ([`ground_level`]) is the start level
/// ([`start_level`]: it holds the way out, or is the most open) and at most
/// [`AUTO_MAX_OVERHEAD_SHARE`] of its walkable samples lie under another
/// level, else pockets. Returns the choice and the line saying why.
pub(super) fn choose_upper_levels(input: &HubInput, spacing: f64) -> (UpperLevels, String) {
    let ground = ground_level(input);
    let start = start_level(input, spacing);
    let share = overhead_share(input, ground, spacing);
    let samples = input
        .levels
        .iter()
        .find(|l| l.level == ground)
        .map_or(0, |l| l.samples.len());
    let way = match way_out_level(input) {
        Some(l) => format!("the way out (a door out of the town) is on level {l}"),
        None => format!("no door leads out of the town; level {start} is the most open"),
    };
    let choice = if start == ground && share <= AUTO_MAX_OVERHEAD_SHARE {
        UpperLevels::Relocate
    } else {
        UpperLevels::Pockets
    };
    let line = format!(
        "upper levels: auto chose {}: ground level {ground}, start level {start} ({way}); \
         {:.1} % of the ground level's {samples} walkable samples lie under another level's \
         walk (relocate at most {:.0} %)",
        match choice {
            UpperLevels::Relocate => "relocate",
            _ => "pockets",
        },
        100.0 * share,
        100.0 * AUTO_MAX_OVERHEAD_SHARE
    );
    (choice, line)
}

/// `[hub_options]` of a hub layer file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubOptions {
    #[serde(default)]
    pub below_deck: BelowDeck,
    #[serde(default)]
    pub upper_levels: UpperLevels,
    #[serde(default)]
    pub exterior: ExteriorMode,
}

/// What a hub builds of its exterior (`[hub_options] exterior`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExteriorMode {
    /// Per hub (the default, [`choose_exterior`]): a cramped town of
    /// walkways stacked over its ground gets the vignette, any other hub
    /// its full exterior.
    #[default]
    Auto,
    /// No exterior walk map: the town map leads straight into every
    /// interior, plus one compact flat plaza holding the outdoor people and
    /// quest objects ([`choose_plaza`]).
    Vignette,
    /// The exterior's pockets (`upper_levels` decides how many).
    Full,
    /// No exterior map at all: the interiors only; outdoor content is listed
    /// as dropped.
    None,
}

/// The environment variable that overrides a hub layer's `[hub_options]
/// exterior` for one build (`auto`, `vignette`, `full` or `none`).
pub const EXTERIOR_ENV: &str = "MF_HUB_EXTERIOR";

/// `exterior = "auto"`: the least number of stacked walk levels (levels
/// with walkable samples) that can make an exterior cramped.
pub(super) const EXTERIOR_MIN_LEVELS: usize = 2;
/// `exterior = "auto"`: the least share of the ground level's walkable
/// samples lying under another level's walk ([`overhead_share`]) that makes
/// it cramped.
pub(super) const EXTERIOR_MIN_COVERED_SHARE: f64 = 0.1;

/// `exterior = "auto"` decided (contracts 12.6, "Exterior"): the vignette
/// when the exterior has at least [`EXTERIOR_MIN_LEVELS`] walk levels, its
/// ground level holds the way out and is the start level, and at least
/// [`EXTERIOR_MIN_COVERED_SHARE`] of the ground's samples lie under another
/// level's walk (a town at the bottom of stacked walkways); else the full
/// exterior (a town of flat decks, or of one level). Returns the choice and
/// the line saying why.
pub(super) fn choose_exterior(input: &HubInput, spacing: f64) -> (ExteriorMode, String) {
    let levels = input
        .levels
        .iter()
        .filter(|l| !l.samples.is_empty())
        .count();
    let ground = ground_level(input);
    let start = start_level(input, spacing);
    let way_out = way_out_level(input);
    let share = overhead_share(input, ground, spacing);
    let cramped = levels >= EXTERIOR_MIN_LEVELS
        && way_out == Some(ground)
        && start == ground
        && share >= EXTERIOR_MIN_COVERED_SHARE;
    let choice = if cramped {
        ExteriorMode::Vignette
    } else {
        ExteriorMode::Full
    };
    let line = format!(
        "exterior: auto chose {}: {levels} walk levels (cramped from {EXTERIOR_MIN_LEVELS}), \
         ground level {ground}, start level {start}, way out {}; {:.1} % of the ground's \
         walkable samples under another level's walk (cramped from {:.0} %)",
        match choice {
            ExteriorMode::Vignette => "vignette",
            _ => "full",
        },
        way_out.map_or("none".to_owned(), |l| format!("on level {l}")),
        100.0 * share,
        100.0 * EXTERIOR_MIN_COVERED_SHARE
    );
    (choice, line)
}

/// The plaza of a vignette ([`choose_plaza`]).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plaza {
    /// Its walkable samples (source space after the yaw).
    pub(super) samples: Vec<[f64; 2]>,
    /// The sample the plaza is centred on.
    pub(super) centre: [f64; 2],
    /// How many of the targets its open area held before the cut.
    pub(super) held: usize,
    /// The line saying how it was chosen.
    pub(super) line: String,
}

/// A target lies in an open area when it is within this many sample
/// spacings of one of its samples ([`choose_plaza`]).
pub(super) const PLAZA_HOLD_SPACINGS: f64 = 2.0;
/// The plaza keeps the open area's samples within this many source units of
/// its centre: compact, one screen or two across.
pub(super) const PLAZA_MAX_RADIUS: f64 = 1400.0;

/// The plaza of a vignette (contracts 12.6, "Plaza"): of the start level's
/// walkable samples, the **open** ones (no sample of a higher level within
/// one spacing over them) are joined into areas (samples within 1.5
/// spacings); the plaza is the area holding the most `targets` (within
/// [`PLAZA_HOLD_SPACINGS`] spacings of one of its samples), ties to the
/// larger, or, when none holds one, the area nearest the targets' centroid;
/// it is centred on its sample nearest the centroid of the targets it holds
/// (all the targets when it holds none) and cut to the samples within
/// [`PLAZA_MAX_RADIUS`] of that centre. `None` without open samples.
pub(super) fn choose_plaza(
    input: &HubInput,
    level: u8,
    spacing: f64,
    targets: &[[f64; 2]],
) -> Option<Plaza> {
    let spacing = spacing.max(1.0);
    let own = input.levels.iter().find(|l| l.level == level)?;
    let cell = |p: &[f64; 2]| {
        (
            (p[0] / spacing).floor() as i64,
            (p[1] / spacing).floor() as i64,
        )
    };
    let mut above: BTreeMap<(i64, i64), Vec<[f64; 2]>> = BTreeMap::new();
    for l in input.levels.iter().filter(|l| l.level > level) {
        for p in &l.samples {
            above.entry(cell(p)).or_default().push(*p);
        }
    }
    let near = |grid: &BTreeMap<(i64, i64), Vec<[f64; 2]>>, p: &[f64; 2], reach: f64| {
        let (cx, cy) = cell(p);
        let r = (reach / spacing).ceil() as i64;
        (cx - r..=cx + r).any(|x| {
            (cy - r..=cy + r).any(|y| {
                grid.get(&(x, y))
                    .is_some_and(|ps| ps.iter().any(|q| (q[0] - p[0]).hypot(q[1] - p[1]) <= reach))
            })
        })
    };
    let open: Vec<[f64; 2]> = own
        .samples
        .iter()
        .filter(|p| !near(&above, p, spacing))
        .copied()
        .collect();
    if open.is_empty() {
        return None;
    }
    // Areas: breadth-first over samples within 1.5 spacings.
    let mut grid: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, p) in open.iter().enumerate() {
        grid.entry(cell(p)).or_default().push(i);
    }
    let mut area = vec![usize::MAX; open.len()];
    let mut areas: Vec<Vec<usize>> = Vec::new();
    for start in 0..open.len() {
        if area[start] != usize::MAX {
            continue;
        }
        let id = areas.len();
        area[start] = id;
        let mut members = vec![start];
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(i) = queue.pop_front() {
            let (cx, cy) = cell(&open[i]);
            for x in cx - 2..=cx + 2 {
                for y in cy - 2..=cy + 2 {
                    for &j in grid.get(&(x, y)).map_or(&[][..], Vec::as_slice) {
                        if area[j] == usize::MAX
                            && (open[j][0] - open[i][0]).hypot(open[j][1] - open[i][1])
                                <= 1.5 * spacing
                        {
                            area[j] = id;
                            members.push(j);
                            queue.push_back(j);
                        }
                    }
                }
            }
        }
        areas.push(members);
    }
    let hold = PLAZA_HOLD_SPACINGS * spacing;
    let held_by = |members: &[usize]| -> Vec<[f64; 2]> {
        targets
            .iter()
            .filter(|t| {
                members
                    .iter()
                    .any(|i| (open[*i][0] - t[0]).hypot(open[*i][1] - t[1]) <= hold)
            })
            .copied()
            .collect()
    };
    let centroid = |pts: &[[f64; 2]]| -> Option<[f64; 2]> {
        (!pts.is_empty()).then(|| {
            let n = pts.len() as f64;
            [
                pts.iter().map(|p| p[0]).sum::<f64>() / n,
                pts.iter().map(|p| p[1]).sum::<f64>() / n,
            ]
        })
    };
    let all = centroid(targets);
    let scored: Vec<(usize, usize, f64)> = areas
        .iter()
        .enumerate()
        .map(|(k, m)| {
            let d = all.map_or(0.0, |c| {
                m.iter()
                    .map(|i| (open[*i][0] - c[0]).hypot(open[*i][1] - c[1]))
                    .fold(f64::INFINITY, f64::min)
            });
            (k, held_by(m).len(), d)
        })
        .collect();
    let best = scored.iter().copied().max_by(|a, b| {
        a.1.cmp(&b.1)
            .then(areas[a.0].len().cmp(&areas[b.0].len()))
            .then(b.2.total_cmp(&a.2))
            .then(b.0.cmp(&a.0))
    })?;
    let best = if best.1 == 0 {
        scored
            .iter()
            .copied()
            .min_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)))?
    } else {
        best
    };
    let members = &areas[best.0];
    let held = held_by(members);
    let aim = centroid(&held).or(all).unwrap_or(open[members[0]]);
    let centre = members.iter().map(|i| open[*i]).min_by(|a, b| {
        (a[0] - aim[0])
            .hypot(a[1] - aim[1])
            .total_cmp(&(b[0] - aim[0]).hypot(b[1] - aim[1]))
    })?;
    let samples: Vec<[f64; 2]> = members
        .iter()
        .map(|i| open[*i])
        .filter(|p| (p[0] - centre[0]).hypot(p[1] - centre[1]) <= PLAZA_MAX_RADIUS)
        .collect();
    let line = format!(
        "plaza: {} open areas on level {level} ({} of {} samples open); chosen the area of {} \
         samples holding {} of {} targets, centred at ({:.0}, {:.0}), {} samples within {:.0} \
         units kept",
        areas.len(),
        open.len(),
        own.samples.len(),
        members.len(),
        best.1,
        targets.len(),
        centre[0],
        centre[1],
        samples.len(),
        PLAZA_MAX_RADIUS
    );
    Some(Plaza {
        samples,
        centre,
        held: best.1,
        line,
    })
}

/// The environment variable that overrides a hub layer's `[hub_options]
/// upper_levels` for one build (`auto`, `pockets` or `relocate`), so an A/B
/// build needs no edit of the tracked layer file.
pub const UPPER_LEVELS_ENV: &str = "MF_HUB_UPPER_LEVELS";

/// `options` with [`UPPER_LEVELS_ENV`] and [`EXTERIOR_ENV`] applied when
/// they are set.
pub(super) fn with_override(options: HubOptions) -> Result<HubOptions, String> {
    let options = match std::env::var(UPPER_LEVELS_ENV) {
        Ok(text) => apply_override(options, &text)?,
        Err(_) => options,
    };
    match std::env::var(EXTERIOR_ENV) {
        Ok(text) => apply_exterior_override(options, &text),
        Err(_) => Ok(options),
    }
}

/// `options` with `exterior` set from `text`.
fn apply_exterior_override(mut options: HubOptions, text: &str) -> Result<HubOptions, String> {
    options.exterior = match text.trim() {
        "auto" => ExteriorMode::Auto,
        "vignette" => ExteriorMode::Vignette,
        "full" => ExteriorMode::Full,
        "none" => ExteriorMode::None,
        other => {
            return Err(format!(
                "{EXTERIOR_ENV} = {other:?}: expected \"auto\", \"vignette\", \"full\" or \
                 \"none\""
            ));
        }
    };
    Ok(options)
}

/// `options` with `upper_levels` set from `text`.
fn apply_override(mut options: HubOptions, text: &str) -> Result<HubOptions, String> {
    options.upper_levels = match text.trim() {
        "auto" => UpperLevels::Auto,
        "pockets" => UpperLevels::Pockets,
        "relocate" => UpperLevels::Relocate,
        other => {
            return Err(format!(
                "{UPPER_LEVELS_ENV} = {other:?}: expected \"auto\", \"pockets\" or \"relocate\""
            ));
        }
    };
    Ok(options)
}

/// The dim of the picture beneath an upper pocket's deck (the lower-level
/// tone's dim, lighter than the profile's 0.55 so the world below reads).
pub(super) const BELOW_DECK_DIM: f64 = 0.3;
/// Pixels down the screen the deck's drop shadow falls on the picture below.
pub(super) const DECK_SHADOW_PX: usize = 10;
/// How dark the deck's shadow makes the picture (0 to 1).
pub(super) const DECK_SHADOW_STRENGTH: f32 = 0.45;

/// What makes a map of the plan part of a hub.
#[derive(Debug, Clone)]
pub(super) struct HubOf {
    /// Index of this hub's state in [`Plan::hubs`].
    pub(super) hub_index: usize,
    /// The hub's display name.
    pub(super) name: String,
    /// The pocket's level; `None` for an interior.
    pub(super) level: Option<u8>,
    /// The hub's lowest pocket level (fallback owner for references of no level).
    pub(super) lowest: u8,
    /// How many pockets the hub has.
    pub(super) of: usize,
    /// The level of every exterior reference (the plan's owners, then the
    /// level split's), by form key.
    pub(super) levels: Arc<BTreeMap<String, u8>>,
}

impl HubOf {
    /// Whether this map lists `reference` (a pocket lists only what its
    /// level owns; a reference of no level goes on the lowest pocket).
    pub(super) fn owns(&self, reference: &str) -> bool {
        match self.level {
            None => true,
            Some(level) => self.levels.get(reference).copied().unwrap_or(self.lowest) == level,
        }
    }
}

/// The hub's plan and the facts its town picture is drawn from.
pub(super) struct HubState {
    pub(super) plan: HubPlan,
    pub(super) options: HubOptions,
    /// `UpperLevels::Relocate`: what moved down, with its source level.
    pub(super) relocated: Vec<Relocated>,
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
    /// The start level (`start_level`): its pocket is the start map.
    pub(super) start: u8,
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

/// Plans every map of a standalone hub layer into `plan` (module notes, step 1).
pub(super) fn plan_maps(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    options: &HubOptions,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let fail = |m: String| stage(format!("hub: {m}"));
    let Some(first) = maps.first() else {
        return Err(fail("the layer has no map".into()));
    };
    // The layer's other maps, numbered from 0 for now (moved behind the
    // pockets below).
    let rest: Vec<usize> = (1..maps.len()).collect();
    super::plan_selected_maps(inputs, mir, maps, &rest, plan)?;
    let all_stems: BTreeSet<String> = plan.maps.iter().map(|m| m.stem.clone()).collect();
    plan_hub_at(
        inputs, mir, maps, first, options, None, &all_stems, 0, 0, false, plan,
    )?;
    Ok(())
}

/// Plans every map of a rendered whole-world layer containing one or more
/// per-map hubs (`map.hub == true`) into `plan`, replacing each hub exterior
/// in place with its pockets and scoping each hub strictly to the interiors
/// of its own world area.
pub(super) fn plan_world_maps(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    world_plan_text: &str,
    plan: &mut Plan,
) -> Result<(), ConvertError> {
    let partition: crate::world::partition::Partition = serde_json::from_str(world_plan_text)
        .map_err(|e| stage(format!("hub: world plan: {e}")))?;
    let area_of: BTreeMap<String, usize> = partition
        .maps
        .iter()
        .filter_map(|m| m.area.map(|a| (m.stem.clone(), a)))
        .collect();
    let all_stems: BTreeSet<String> = maps.iter().map(|m| m.slice.map_stem()).collect();
    let mut deferred: Vec<(usize, &LayerMap)> = Vec::new();
    let mut batch: Vec<usize> = Vec::new();
    for (idx, map) in maps.iter().enumerate() {
        if map.hub && !map.slice.is_interior() {
            if !batch.is_empty() {
                super::plan_selected_maps(inputs, mir, maps, &batch, plan)?;
                batch.clear();
            }
            deferred.push((plan.maps.len(), map));
        } else {
            batch.push(idx);
        }
    }
    if !batch.is_empty() {
        super::plan_selected_maps(inputs, mir, maps, &batch, plan)?;
    }
    let mut shift = 0usize;
    for (orig_pos, ext_map) in deferred {
        let insert_at = orig_pos + shift;
        let hub_index = plan.hubs.len();
        let ext_stem = ext_map.slice.map_stem();
        let ext_area = area_of.get(&ext_stem).copied();
        let allowed: BTreeSet<String> = plan
            .maps
            .iter()
            .filter(|m| {
                m.interior.is_some()
                    && ext_area.is_some()
                    && area_of.get(&m.stem).copied() == ext_area
            })
            .map(|m| m.stem.clone())
            .collect();
        let inserted = plan_hub_at(
            inputs,
            mir,
            maps,
            ext_map,
            &ext_map.hub_options,
            Some(&allowed),
            &all_stems,
            insert_at,
            hub_index,
            true,
            plan,
        )?;
        shift += inserted;
    }
    Ok(())
}

/// Plans one hub exterior map (`first`) and splices its pockets into
/// `plan.maps` at `insert_at`, returning the number of maps inserted.
#[allow(clippy::too_many_arguments)]
fn plan_hub_at(
    inputs: &Inputs,
    mir: &Mir,
    maps: &[LayerMap],
    first: &LayerMap,
    options: &HubOptions,
    allowed_interiors: Option<&BTreeSet<String>>,
    all_stems: &BTreeSet<String>,
    insert_at: usize,
    hub_index: usize,
    fallback_single_level: bool,
    plan: &mut Plan,
) -> Result<usize, ConvertError> {
    let fail = |m: String| stage(format!("hub: {m}"));
    let one = inputs.for_map(&first.slice);
    if first.slice.is_interior() || one.districts()?.is_some() {
        return Err(fail(format!(
            "the hub map {} must be an exterior without districts",
            first.slice.map_stem()
        )));
    }
    // The whole exterior, its navmesh in the camera box, with its levels.
    let probe_time = crate::timings::span("hub probe");
    let probe_inputs = focus_probe(&one, mir)?;
    let mut probe_stairs = Vec::new();
    let (whole, split) = plan_exterior_with(&probe_inputs, mir, 0, &mut probe_stairs, None, None)?;
    drop(probe_time);
    let Some(split) = split.filter(|s| s.level_count() > 1) else {
        if fallback_single_level {
            for stair in &mut plan.stairs {
                for end in &mut stair.ends {
                    if end.map >= insert_at {
                        end.map += 1;
                    }
                }
            }
            for mut stair in probe_stairs {
                for end in &mut stair.ends {
                    end.map = insert_at;
                }
                plan.stairs.push(stair);
            }
            plan.maps.insert(insert_at, whole);
            return Ok(1);
        }
        return Err(fail(format!(
            "the start map {} has one level: a hub needs levels = \"auto\" and stacked levels",
            whole.stem
        )));
    };
    let scoped_others: Vec<&MapRun> = plan
        .maps
        .iter()
        .filter(|m| allowed_interiors.is_none_or(|a| a.contains(&m.stem)))
        .collect();
    let facts_time = crate::timings::span("hub facts");
    let (mut input, mut levels, door_notes) =
        facts(inputs, mir, &whole, &split, &scoped_others, all_stems)?;
    drop(facts_time);
    let mut options = *options;
    let mut why: Vec<String> = door_notes.iter().map(|(_, n)| n.clone()).collect();
    // The exterior mode first (contracts 12.6, "Exterior").
    if options.exterior == ExteriorMode::Auto {
        let (choice, line) = choose_exterior(&input, input.spacing);
        options.exterior = choice;
        why.push(line);
    } else {
        why.push(format!("exterior: {:?} (as set)", options.exterior).to_ascii_lowercase());
    }
    let reduced = matches!(
        options.exterior,
        ExteriorMode::Vignette | ExteriorMode::None
    );
    if reduced {
        // One ground pocket at most: the plaza.
        options.upper_levels = UpperLevels::Relocate;
    } else if options.upper_levels == UpperLevels::Auto {
        let (choice, line) = choose_upper_levels(&input, input.spacing);
        options.upper_levels = choice;
        why.push(line);
    }
    let start = start_level(&input, input.spacing);
    let ground = ground_level(&input);
    // The plaza, chosen before the upper levels are folded away (its
    // openness reads them).
    let targets: Vec<[f64; 2]> = input
        .content
        .iter()
        .filter(|c| c.kind != ContentKind::Creature)
        .map(|c| [f64::from(c.position[0]), f64::from(c.position[1])])
        .collect();
    let plaza = (options.exterior == ExteriorMode::Vignette && !targets.is_empty())
        .then(|| choose_plaza(&input, ground, input.spacing, &targets))
        .flatten();
    if let Some(p) = &plaza {
        why.push(p.line.clone());
    }
    let relocated = if options.upper_levels == UpperLevels::Relocate {
        relocate_input(&mut input, &mut levels)
    } else {
        Vec::new()
    };
    let mut dropped_outdoor: Vec<String> = Vec::new();
    if reduced {
        // No exterior door is built (the plaza holds no building and the
        // way out stands beyond it): the town map leads into every
        // interior, and every interior's doors out open the town map.
        for d in &mut input.doors {
            d.level = NOT_BUILT_LEVEL;
        }
        if plaza.is_none() {
            // Nothing outdoors is built: the outdoor content is dropped.
            dropped_outdoor = input
                .content
                .iter()
                .filter(|c| c.kind != ContentKind::Creature)
                .map(|c| format!("{} `{}` ({:?})", c.name, c.reference, c.kind))
                .collect();
            input.content.clear();
        }
    }
    let font = inputs.f2_file(emit::townmap::LABEL_FONT_FILE)?;
    let measure = |text: &str| emit::townmap::label_width(&font, text).unwrap_or(u32::MAX);
    let mut hub_plan = map_builder::hub::plan_hub(&input, &measure).map_err(stage)?;
    // The plaza's own label and arrival.
    if let (Some(p), Some(pocket)) = (&plaza, hub_plan.pockets.first_mut()) {
        let full = format!("{} {PLAZA_WORD}", hub_plan.name);
        let label = if measure(&full) <= map_builder::hub::LABEL_PIXELS {
            full
        } else {
            PLAZA_WORD.to_owned()
        };
        let old = std::mem::replace(&mut pocket.label, label.clone());
        pocket.entrance_target = p.centre;
        pocket.entrance_from = "the plaza's centre".to_owned();
        let height = f64::from(pocket.height);
        for e in hub_plan.entrances.iter_mut().filter(|e| e.label == old) {
            e.label = label.clone();
            e.anchor = [p.centre[0], p.centre[1], height];
        }
    }
    if !dropped_outdoor.is_empty() {
        why.push(format!(
            "exterior none: {} outdoor people and objects not built: {}",
            dropped_outdoor.len(),
            dropped_outdoor.join(", ")
        ));
    }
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
    lines.extend(why.iter().cloned());
    let levels = Arc::new(levels);
    let of = hub_plan.pockets.len();
    let lowest = hub_plan.pockets.first().map_or(0, |p| p.level);

    // One map per pocket.
    let mut pockets: Vec<MapRun> = Vec::new();
    for (k, pocket) in hub_plan.pockets.iter().enumerate() {
        let _t = crate::timings::span(format!("plan pocket {}", pocket.stem));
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
        // A plaza fits its own samples alone.
        if let Some(p) = &plaza {
            extra = p.samples.clone();
            extra.push(p.centre);
        }
        let fitted = focus_fit_from(
            &one,
            mir,
            maps,
            &probe_inputs,
            &whole,
            &probe_stairs,
            Some(pocket.level),
            &extra,
            plaza.is_some(),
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
        map.split_lines.extend(
            door_notes
                .iter()
                .filter(|(level, _)| *level == pocket.level)
                .map(|(_, n)| n.clone()),
        );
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
            hub_index,
            name: hub_plan.name.clone(),
            level: Some(pocket.level),
            lowest,
            of,
            levels: levels.clone(),
        });
        if let Some(p) = &plaza {
            let notes = crop_to_plaza(
                &mut map,
                p,
                &input.content,
                input.spacing,
                mir,
                (&levels, pocket.level),
            )?;
            map.split_lines.extend(notes.iter().cloned());
            lines.extend(notes);
        }
        pockets.push(map);
    }
    for map in &mut plan.maps {
        if allowed_interiors.is_some_and(|a| !a.contains(&map.stem)) {
            continue;
        }
        if let Some(build) = hub_plan.interior_build(&map.stem) {
            map.build_options.hub = Some(build);
            map.hub = Some(HubOf {
                hub_index,
                name: hub_plan.name.clone(),
                level: None,
                lowest,
                of,
                levels: levels.clone(),
            });
        }
    }
    // Pockets first: the start map is the start level's pocket (the way
    // out's, else the most open), the others after it in level order.
    if let Some(at) = hub_plan.pockets.iter().position(|p| p.level == start)
        && at > 0
    {
        pockets[..=at].rotate_right(1);
        lines.push(format!(
            "start: the pocket of level {start} (`{}`)",
            hub_plan.pockets[at].stem
        ));
    }
    let n = pockets.len();
    for stair in &mut plan.stairs {
        for end in &mut stair.ends {
            if end.map >= insert_at {
                end.map += n;
            }
        }
    }
    plan.maps.splice(insert_at..insert_at, pockets);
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
    plan.hubs.push(HubState {
        relocated,
        options,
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
        start,
        lines,
    });
    Ok(n)
}

/// The storeys of an interior that are built ([`drop_dead_storeys`]): of
/// `count`, those a traveller arrives on (`arrivals`: the entrance's, a
/// door's in from the town or another map, a stair's landing); all of them
/// when none is known to be arrived on.
pub(super) fn kept_storeys(count: usize, arrivals: &BTreeSet<usize>) -> Vec<usize> {
    let kept: Vec<usize> = (0..count).filter(|e| arrivals.contains(e)).collect();
    if kept.is_empty() {
        (0..count).collect()
    } else {
        kept
    }
}

/// A hub interior's storeys nothing arrives on (no door in from the town
/// or another map of the layer, no stair landing; the entrance's storey by
/// its first door's height only when neither is known) are not built (contracts 12.6, "Interiors"): an unreachable elevation would hold
/// one dead hex for the walker, and its people and objects could never be
/// reached. The kept runs are renumbered from 0 in order, with the map's
/// entrance elevation, the stairs' landings and the lower-storey contexts
/// (dropped with their source); the map's notes name what went.
/// [`drop_dead_storeys`] over every hub interior, after the coherent
/// routes (whose collapsed stairs lead nowhere in the build); whether a
/// storey went (the caller plans the routes again).
pub(super) fn drop_all_dead_storeys(plan: &mut Plan) -> bool {
    if plan.hubs.is_empty() {
        return false;
    }
    let interiors: Vec<(String, BTreeSet<String>)> = plan
        .hubs
        .iter()
        .flat_map(|state| state.plan.interiors.iter())
        .map(|i| {
            (
                i.stem.clone(),
                i.town_doors
                    .iter()
                    .chain(&i.linked_doors)
                    .cloned()
                    .collect(),
            )
        })
        .collect();
    let mut any = false;
    for m in 0..plan.maps.len() {
        let Some((_, arriving)) = interiors
            .iter()
            .find(|(stem, _)| *stem == plan.maps[m].stem)
        else {
            continue;
        };
        let collapsed: BTreeSet<String> = plan.maps[m]
            .build_options
            .routes
            .as_ref()
            .map(|r| {
                r.collapsed_stairs()
                    .iter()
                    .map(|s| s.label.clone())
                    .collect()
            })
            .unwrap_or_default();
        any |= drop_dead_storeys(plan, m, arriving, &collapsed);
    }
    any
}

/// One map of [`drop_all_dead_storeys`]: `collapsed` are the stairs (by
/// label) the routes leave out, which bring no traveller. Whether a storey
/// went.
pub(super) fn drop_dead_storeys(
    plan: &mut Plan,
    m: usize,
    arriving: &BTreeSet<String>,
    collapsed: &BTreeSet<String>,
) -> bool {
    let map = &plan.maps[m];
    if map.interior.is_none() || map.runs.len() < 2 {
        return false;
    }
    let mut arrivals: BTreeSet<usize> = BTreeSet::new();
    for (e, run) in map.runs.iter().enumerate() {
        if run
            .doors
            .as_ref()
            .is_some_and(|d| d.iter().any(|k| arriving.contains(k)))
        {
            arrivals.insert(e);
        }
    }
    for stair in plan.stairs.iter().filter(|s| !collapsed.contains(&s.label)) {
        for end in &stair.ends {
            if end.map == m {
                arrivals.insert(usize::from(end.elevation));
            }
        }
    }
    // The storey the interior's entrance was first put on (by its first
    // door's height) counts only when no door in and no stair says where
    // travellers arrive.
    if arrivals.is_empty()
        && let Some(e) = map.entrance_elevation
    {
        arrivals.insert(usize::from(e));
    }
    let kept = kept_storeys(map.runs.len(), &arrivals);
    if kept.len() == map.runs.len() {
        return false;
    }
    let new_of = |old: usize| kept.iter().position(|k| *k == old);
    let map = &mut plan.maps[m];
    let old_runs = std::mem::take(&mut map.runs);
    let mut dropped = Vec::new();
    for (old, mut run) in old_runs.into_iter().enumerate() {
        let Some(new) = new_of(old) else {
            dropped.push(format!(
                "{} ({}, {} references)",
                run.label,
                run.what,
                run.references.len()
            ));
            continue;
        };
        run.label = run
            .label
            .replace(&format!("elevation {old}"), &format!("elevation {new}"));
        run.elevation = new as u8;
        run.context = run.context.take().and_then(|mut c| {
            c.source = new_of(c.source)?;
            Some(c)
        });
        map.runs.push(run);
    }
    // An entrance on a dropped storey moves to the first kept one.
    map.entrance_elevation = map
        .entrance_elevation
        .map(|e| new_of(usize::from(e)).unwrap_or(0) as u8);
    map.split_lines.push(format!(
        "hub interior: {} storeys nothing arrives on not built (no door in, no stair \
         landing the routes keep): {}; the {} kept renumbered from elevation 0",
        dropped.len(),
        dropped.join("; "),
        kept.len()
    ));
    // A stair to a dropped storey goes with it (the routes collapsed it).
    plan.stairs.retain(|stair| {
        stair
            .ends
            .iter()
            .all(|end| end.map != m || new_of(usize::from(end.elevation)).is_some())
    });
    for stair in &mut plan.stairs {
        for end in &mut stair.ends {
            if end.map == m
                && let Some(new) = new_of(usize::from(end.elevation))
            {
                end.elevation = new as u8;
            }
        }
    }
    true
}

/// A plaza hex is one whose centre lies within this many sample spacings of
/// a plaza sample.
pub(super) const PLAZA_WALK_SPACINGS: f64 = 1.0;
/// Relocated targets stand at least this many spacings apart, and from the
/// plaza's centre (the arrival).
pub(super) const PLAZA_SPOT_SPACINGS: f64 = 2.0;
/// A static at most this tall (its box) is a low prop the plaza keeps.
pub(super) const PLAZA_PROP_MAX_Z: f32 = 96.0;
/// A ground piece the plaza keeps is at least this wide both ways (units).
pub(super) const PLAZA_GROUND_MIN_SIDE: f32 = 256.0;

/// The plaza vignette's map (contracts 12.6, "Plaza"): only the plaza's
/// hexes walk (`BuildOptions::walk_only`); of the statics standing over it
/// only the ground pieces (at least [`PLAZA_GROUND_MIN_SIDE`] wide, bottom
/// under its floor, top at most four props over it) and the low props (at
/// most [`PLAZA_PROP_MAX_Z`] tall) are painted, everything else of the town
/// (buildings, walkways, poles, doors) is left out; every outdoor target
/// (`content`: people and quest or script objects, creatures aside) the
/// plaza does not hold is moved to a clear plaza spot (the plaza sample
/// nearest its own place at least [`PLAZA_SPOT_SPACINGS`] from the arrival
/// and the other moved targets), an object with the short run of small
/// statics it touches (within `DRESSING_TOUCH_UNITS`, at most
/// `DRESSING_RUN_HOPS` pieces away: the pipe a leak sits on), standing on
/// the plaza's floor there; other people outside it are not placed. The
/// picture fades to dark away from the plaza (`MapRun::plaza`). Returns the
/// notes.
pub(super) fn crop_to_plaza(
    map: &mut MapRun,
    plaza: &Plaza,
    content: &[HubContent],
    spacing: f64,
    mir: &Mir,
    (owners, level): (&BTreeMap<String, u8>, u8),
) -> Result<Vec<String>, ConvertError> {
    let spacing = spacing.max(1.0);
    let frame = map_builder::walk::Frame::new(&map.window, &map.projection).map_err(stage)?;
    let cell = |p: [f64; 2]| {
        (
            (p[0] / spacing).floor() as i64,
            (p[1] / spacing).floor() as i64,
        )
    };
    let mut grid: BTreeMap<(i64, i64), Vec<[f64; 2]>> = BTreeMap::new();
    for p in &plaza.samples {
        grid.entry(cell(*p)).or_default().push(*p);
    }
    let nearest = |p: [f64; 2]| -> f64 {
        let (cx, cy) = cell(p);
        let mut best = f64::INFINITY;
        for x in cx - 3..=cx + 3 {
            for y in cy - 3..=cy + 3 {
                for q in grid.get(&(x, y)).map_or(&[][..], Vec::as_slice) {
                    best = best.min((q[0] - p[0]).hypot(q[1] - p[1]));
                }
            }
        }
        best
    };
    let reach = PLAZA_WALK_SPACINGS * spacing;
    let hexes: BTreeSet<i32> = (0..map_builder::walk::HEXES as i32)
        .filter(|h| {
            frame
                .hex_centre_tile(*h)
                .map(|t| frame.source_of_tile(t))
                .is_some_and(|p| nearest(p) <= reach)
        })
        .collect();
    let hexes = Arc::new(hexes);
    map.build_options.walk_only = Some(hexes.clone());
    map.plaza = Some(hexes.clone());
    let mut notes = vec![format!(
        "plaza: {} walkable hexes within {:.0} units of the plaza's {} samples",
        hexes.len(),
        reach,
        plaza.samples.len()
    )];
    let cells: Vec<mir::CellDoc> = map.cells.clone();
    let Some(run) = map.runs.first_mut() else {
        return Ok(notes);
    };
    // The floor: the run's walkable navmesh vertices.
    let walk: Vec<[f32; 3]> = super::run_triangles(run, &cells)
        .into_iter()
        .flatten()
        .collect();
    let floor_at = |p: [f64; 2]| -> Option<f32> {
        walk.iter()
            .min_by(|a, b| {
                let d = |v: &&[f32; 3]| (f64::from(v[0]) - p[0]).hypot(f64::from(v[1]) - p[1]);
                d(a).total_cmp(&d(b))
            })
            .map(|v| v[2])
    };
    let mut boxes: BTreeMap<String, Option<[[f32; 3]; 2]>> = BTreeMap::new();
    let mut box_of = |r: &mir::Reference| -> Option<[[f32; 3]; 2]> {
        let hash = r.mesh.as_ref()?;
        let local = *boxes
            .entry(hash.clone())
            .or_insert_with(|| mir.mesh(hash).ok().and_then(|m| super::mesh_box(&m)));
        Some(super::placed_box(local?, &r.transform.matrix()))
    };
    let statics =
        |r: &mir::Reference| matches!(r.base_kind.as_deref(), Some("STAT" | "SCOL" | "MSTT"));
    let hold = PLAZA_HOLD_SPACINGS * spacing;
    // The targets outside the plaza, with their spots.
    let mut used: Vec<[f64; 2]> = vec![plaza.centre];
    let mut moves: BTreeMap<String, [f32; 3]> = BTreeMap::new();
    let mut moved_notes = Vec::new();
    let targets: Vec<&HubContent> = content
        .iter()
        .filter(|c| c.kind != ContentKind::Creature)
        .collect();
    // Spots: the plaza's inner samples (six others within 1.5 spacings),
    // off its edge.
    let inner: Vec<[f64; 2]> = plaza
        .samples
        .iter()
        .filter(|p| {
            plaza
                .samples
                .iter()
                .filter(|q| (q[0] - p[0]).hypot(q[1] - p[1]) <= 1.5 * spacing)
                .count()
                > 6
        })
        .copied()
        .collect();
    // ... on the plaza's main walkable part (the walkers of its hexes
    // joined to the arrival's), with every neighbour walkable too.
    let walkers: BTreeSet<i32> = run
        .slicer_config
        .landmark_walkers
        .iter()
        .flatten()
        .copied()
        .filter(|h| hexes.contains(h))
        .collect();
    let arrival_hex = frame.hex_of_source(plaza.centre[0], plaza.centre[1]);
    let main: BTreeSet<i32> = {
        let seed = arrival_hex
            .filter(|h| walkers.contains(h))
            .or_else(|| walkers.iter().next().copied());
        let mut seen = BTreeSet::new();
        let mut queue: std::collections::VecDeque<i32> = seed.into_iter().collect();
        seen.extend(queue.iter().copied());
        while let Some(h) = queue.pop_front() {
            for m in map_builder::walk::neighbours(h) {
                if walkers.contains(&m) && seen.insert(m) {
                    queue.push_back(m);
                }
            }
        }
        seen
    };
    let clear = |p: &[f64; 2]| {
        frame.hex_of_source(p[0], p[1]).is_some_and(|h| {
            main.contains(&h) && map_builder::walk::neighbours(h).all(|m| main.contains(&m))
        })
    };
    let inner: Vec<[f64; 2]> = inner.into_iter().filter(|p| clear(p)).collect();
    let spot_pool = if inner.is_empty() {
        plaza.samples.iter().filter(|p| clear(p)).copied().collect()
    } else {
        inner
    };
    let boxes_of: BTreeMap<String, [[f32; 3]; 2]> = run
        .references
        .iter()
        .filter_map(|r| box_of(r).map(|b| (r.form.to_string(), b)))
        .collect();
    for c in &targets {
        let at = [f64::from(c.position[0]), f64::from(c.position[1])];
        // Held when its place, or for an object any corner of its box,
        // lies within reach of the plaza (a large object stays put).
        let mut probes = vec![at];
        if let Some(b) = boxes_of.get(&c.reference) {
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                probes.push([f64::from(b[x][0]), f64::from(b[y][1])]);
            }
        }
        if probes.iter().any(|p| nearest(*p) <= hold) {
            continue;
        }
        let mut spots = spot_pool.clone();
        spots.sort_by(|a, b| {
            (a[0] - at[0])
                .hypot(a[1] - at[1])
                .total_cmp(&(b[0] - at[0]).hypot(b[1] - at[1]))
                .then(a[0].total_cmp(&b[0]))
                .then(a[1].total_cmp(&b[1]))
        });
        let gap = PLAZA_SPOT_SPACINGS * spacing;
        let Some(spot) = spots
            .iter()
            .find(|q| used.iter().all(|u| (u[0] - q[0]).hypot(u[1] - q[1]) >= gap))
            .copied()
        else {
            moved_notes.push(format!("{}: no clear plaza spot left", c.name));
            continue;
        };
        used.push(spot);
        let from_floor = floor_at(at).unwrap_or(c.position[2]);
        let to_floor = floor_at(spot).unwrap_or(from_floor);
        let delta = [
            (spot[0] - at[0]) as f32,
            (spot[1] - at[1]) as f32,
            to_floor - from_floor,
        ];
        moves.insert(c.reference.clone(), delta);
        moved_notes.push(format!(
            "{} `{}` moved {:.0} units into the plaza",
            c.name,
            c.reference,
            (spot[0] - at[0]).hypot(spot[1] - at[1])
        ));
    }
    // An object's short run of small statics moves with it.
    let object_keys: BTreeSet<String> = targets
        .iter()
        .filter(|c| c.kind != ContentKind::Person)
        .map(|c| c.reference.clone())
        .filter(|k| moves.contains_key(k))
        .collect();
    let mut run_moves: BTreeMap<String, [f32; 3]> = BTreeMap::new();
    for key in &object_keys {
        let delta = moves[key];
        let Some(seed) = run.references.iter().find(|r| &r.form.to_string() == key) else {
            continue;
        };
        let Some(mut frontier) = box_of(seed).map(|b| vec![b]) else {
            continue;
        };
        for _ in 0..crate::dressing::DRESSING_RUN_HOPS {
            let mut next = Vec::new();
            for r in &run.references {
                let k = r.form.to_string();
                if !statics(r) || moves.contains_key(&k) || run_moves.contains_key(&k) {
                    continue;
                }
                let Some(b) = box_of(r) else { continue };
                let side = (b[1][0] - b[0][0]).max(b[1][1] - b[0][1]);
                if side > crate::dressing::DRESSING_MAX_SIDE {
                    continue;
                }
                let t = crate::dressing::DRESSING_TOUCH_UNITS;
                let touches = frontier
                    .iter()
                    .any(|f| (0..3).all(|i| b[0][i] <= f[1][i] + t && f[0][i] <= b[1][i] + t));
                if touches {
                    run_moves.insert(k, delta);
                    next.push(b);
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
    }
    let attached = run_moves.len();
    moves.extend(run_moves);
    for r in run.references.iter_mut().chain(map.references.iter_mut()) {
        if let Some(d) = moves.get(&r.form.to_string()) {
            for k in 0..3 {
                r.transform.position[k] += d[k];
            }
        }
    }
    // What the plaza paints and places.
    let content_keys: BTreeSet<String> = targets.iter().map(|c| c.reference.clone()).collect();
    let floor = floor_at(plaza.centre).unwrap_or(0.0);
    let over = |b: &[[f32; 3]; 2]| -> bool {
        plaza.samples.iter().any(|p| {
            p[0] >= f64::from(b[0][0]) - reach
                && p[0] <= f64::from(b[1][0]) + reach
                && p[1] >= f64::from(b[0][1]) - reach
                && p[1] <= f64::from(b[1][1]) + reach
        })
    };
    let inside = |r: &mir::Reference| {
        nearest([
            f64::from(r.transform.position[0]),
            f64::from(r.transform.position[1]),
        ]) <= hold
    };
    let mut kept_statics = 0usize;
    let mut left_statics = 0usize;
    let mut left_other = 0usize;
    let before = run.references.len();
    let mut keep_keys: BTreeSet<String> = BTreeSet::new();
    for r in &run.references {
        let key = r.form.to_string();
        let keep = if moves.contains_key(&key) || content_keys.contains(&key) {
            true
        } else if r.base_kind.as_deref() == Some("DOOR")
            || owners.get(&key).is_some_and(|l| *l != level)
        {
            // Doors, and what another level owns (the builder would drop
            // it from the plaza anyway).
            false
        } else if statics(r) {
            match box_of(r) {
                Some(b) if over(&b) => {
                    let low = b[1][2] - b[0][2] <= PLAZA_PROP_MAX_Z;
                    // A ground piece: wide, its bottom under the plaza's
                    // floor and its top no higher than a few props over it
                    // (a slender pole is no ground piece).
                    let side = (b[1][0] - b[0][0]).min(b[1][1] - b[0][1]);
                    let ground = side >= PLAZA_GROUND_MIN_SIDE
                        && b[0][2] <= floor
                        && b[1][2] <= floor + 4.0 * PLAZA_PROP_MAX_Z;
                    low || ground
                }
                _ => false,
            }
        } else {
            inside(r)
        };
        if keep {
            keep_keys.insert(key);
            kept_statics += usize::from(statics(r));
        } else if statics(r) {
            left_statics += 1;
        } else {
            left_other += 1;
        }
    }
    run.references
        .retain(|r| keep_keys.contains(&r.form.to_string()));
    // People outside the plaza that are no target are not placed.
    let mut people_left = 0usize;
    map.references.retain(|r| {
        let person = matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"));
        let key = r.form.to_string();
        let keep = !person || content_keys.contains(&key) || moves.contains_key(&key) || inside(r);
        people_left += usize::from(!keep);
        keep
    });
    notes.push(format!(
        "plaza: {} of {before} references painted or placed ({kept_statics} ground pieces and low \
         props); left out {left_statics} statics (buildings, walkways, poles over or beyond it) \
         and {left_other} other references beyond it, {people_left} people beyond it not placed",
        run.references.len()
    ));
    notes.push(format!(
        "plaza: {} targets moved in, with {attached} attached statics{}",
        moved_notes.len(),
        if moved_notes.is_empty() {
            String::new()
        } else {
            format!(": {}", moved_notes.join("; "))
        }
    ));
    Ok(notes)
}

/// The plaza vignette's fade: pixels beyond the plaza's edge over which the
/// picture darkens, the share of its light left beyond, and the cell of the
/// distance field (pixels).
pub(super) const PLAZA_FADE_PX: f32 = 112.0;
pub(super) const PLAZA_FADE_FLOOR: f32 = 0.12;
const PLAZA_FADE_CELL: i64 = 8;

/// The plaza's hexes with its holes filled: every hex not on the plaza that
/// the map's edge cannot reach without crossing it (a pool, a statue's
/// foot) counts as plaza for the fade.
fn plaza_filled(hexes: &BTreeSet<i32>) -> Vec<bool> {
    let n = map_builder::walk::HEXES;
    let mut outside = vec![false; n];
    let mut queue = std::collections::VecDeque::new();
    for h in 0..n as i32 {
        let (c, r) = (h % 200, h / 200);
        if (c == 0 || r == 0 || c == 199 || r == 199) && !hexes.contains(&h) {
            outside[h as usize] = true;
            queue.push_back(h);
        }
    }
    while let Some(h) = queue.pop_front() {
        for m in map_builder::walk::neighbours(h) {
            if !outside[m as usize] && !hexes.contains(&m) {
                outside[m as usize] = true;
                queue.push_back(m);
            }
        }
    }
    outside.iter().map(|o| !o).collect()
}

/// Darkens `planes` away from the plaza (contracts 12.6, "Plaza"): full
/// light over the plaza (its holes filled), falling linearly over
/// [`PLAZA_FADE_PX`] screen pixels beyond its edge to [`PLAZA_FADE_FLOOR`]
/// of it, the distance read from a field of [`PLAZA_FADE_CELL`]-pixel
/// cells (chamfer 3-4) interpolated per pixel so the edge is soft, not
/// stepped by hexes; each colour taken back to the nearest palette entry
/// (never index 0). The world beyond ends in a dark vignette, with no flat
/// fill and no wall.
pub(super) fn plaza_fade(
    planes: &mut backdrop::Planes,
    hexes: &BTreeSet<i32>,
    palette: &PaletteMap,
) {
    let filled = plaza_filled(hexes);
    let grid = vault_formats::HexGrid::default();
    let (w, h) = (i64::from(planes.width), i64::from(planes.height));
    let c = PLAZA_FADE_CELL;
    let (cw, ch) = ((w + c - 1) / c + 1, (h + c - 1) / c + 1);
    let inside = |x: i64, y: i64| -> bool {
        let p = [planes.origin[0] + x as i32, planes.origin[1] + y as i32];
        grid.pick_hex(p)
            .and_then(|h| usize::try_from(h).ok())
            .is_some_and(|h| filled.get(h).copied().unwrap_or(false))
    };
    let big = u32::MAX / 4;
    let mut d: Vec<u32> = (0..cw * ch)
        .map(|k| {
            if inside((k % cw) * c, (k / cw) * c) {
                0
            } else {
                big
            }
        })
        .collect();
    let at = |x: i64, y: i64| (y * cw + x) as usize;
    for y in 0..ch {
        for x in 0..cw {
            let mut v = d[at(x, y)];
            if x > 0 {
                v = v.min(d[at(x - 1, y)] + 3);
            }
            if y > 0 {
                v = v.min(d[at(x, y - 1)] + 3);
                if x > 0 {
                    v = v.min(d[at(x - 1, y - 1)] + 4);
                }
                if x + 1 < cw {
                    v = v.min(d[at(x + 1, y - 1)] + 4);
                }
            }
            d[at(x, y)] = v;
        }
    }
    for y in (0..ch).rev() {
        for x in (0..cw).rev() {
            let mut v = d[at(x, y)];
            if x + 1 < cw {
                v = v.min(d[at(x + 1, y)] + 3);
            }
            if y + 1 < ch {
                v = v.min(d[at(x, y + 1)] + 3);
                if x + 1 < cw {
                    v = v.min(d[at(x + 1, y + 1)] + 4);
                }
                if x > 0 {
                    v = v.min(d[at(x - 1, y + 1)] + 4);
                }
            }
            d[at(x, y)] = v;
        }
    }
    // Distance in pixels at a cell corner (chamfer units of a third cell).
    let px = |x: i64, y: i64| -> f32 {
        let v = d[at(x.clamp(0, cw - 1), y.clamp(0, ch - 1))];
        if v >= big {
            f32::INFINITY
        } else {
            v as f32 / 3.0 * c as f32
        }
    };
    const LEVELS: usize = 32;
    let mut cache: BTreeMap<(u8, usize), u8> = BTreeMap::new();
    let wi = planes.width as usize;
    for (k, colour) in planes.colour.iter_mut().enumerate() {
        if *colour == 0 {
            continue;
        }
        let (x, y) = ((k % wi) as i64, (k / wi) as i64);
        let (gx, gy) = (x / c, y / c);
        let (fx, fy) = ((x % c) as f32 / c as f32, (y % c) as f32 / c as f32);
        let corners = [
            px(gx, gy),
            px(gx + 1, gy),
            px(gx, gy + 1),
            px(gx + 1, gy + 1),
        ];
        let dist = if corners.iter().any(|v| !v.is_finite()) {
            corners
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min)
                .max(PLAZA_FADE_PX)
        } else {
            let top = corners[0] * (1.0 - fx) + corners[1] * fx;
            let bottom = corners[2] * (1.0 - fx) + corners[3] * fx;
            top * (1.0 - fy) + bottom * fy
        };
        let t = (dist / PLAZA_FADE_PX).clamp(0.0, 1.0);
        let level = (t * LEVELS as f32).round() as usize;
        if level == 0 {
            continue;
        }
        *colour = *cache.entry((*colour, level)).or_insert_with(|| {
            let f = 1.0 - level as f32 / LEVELS as f32 * (1.0 - PLAZA_FADE_FLOOR);
            let rgb = palette
                .colour(*colour)
                .map(|v| (f32::from(v) * f).round() as u8);
            let n = palette.nearest(rgb);
            if n == 0 { *colour } else { n }
        });
    }
}

/// The level a reduced exterior (vignette or none) puts every exterior door
/// on: no pocket has it, so no door is built there.
pub(super) const NOT_BUILT_LEVEL: u8 = u8::MAX;
/// The plaza vignette's label word (`"<hub> Plaza"`, or the word alone when
/// that is too wide).
pub(super) const PLAZA_WORD: &str = "Plaza";

/// One reference moved down to the ground pocket./// One reference moved down to the ground pocket.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Relocated {
    pub(super) reference: String,
    pub(super) name: String,
    pub(super) kind: ContentKind,
    pub(super) from_level: u8,
    pub(super) position: [f32; 3],
}

/// The ground level of a hub: the level of its way out (a teleport door
/// out of the exterior's cells), else the lowest level with walkable
/// samples.
pub(super) fn ground_level(input: &HubInput) -> u8 {
    way_out_level(input)
        .or_else(|| {
            input
                .levels
                .iter()
                .filter(|l| !l.samples.is_empty())
                .map(|l| l.level)
                .min()
        })
        .unwrap_or(0)
}

/// `UpperLevels::Relocate` (contracts 12.6, "Option 2"): the hub input
/// keeps its ground level alone, so the plan builds one pocket and every
/// crossing to an upper level is a sealed edge; every person and every
/// quest- or script-referenced object of an upper level (creatures are not
/// moved) is owned by the ground level instead, so the ground pocket places
/// it (a person on the nearest free walkable hex, an object at its place
/// projected down with an approach opened); doors of upper levels are not
/// built (their interiors keep their own town-map entrances). Returns what
/// moved.
pub(super) fn relocate_input(
    input: &mut HubInput,
    levels: &mut BTreeMap<String, u8>,
) -> Vec<Relocated> {
    let ground = ground_level(input);
    input.levels.retain(|l| l.level == ground);
    let mut moved = Vec::new();
    for c in &mut input.content {
        if c.level == ground || c.kind == ContentKind::Creature {
            continue;
        }
        moved.push(Relocated {
            reference: c.reference.clone(),
            name: c.name.clone(),
            kind: c.kind,
            from_level: c.level,
            position: c.position,
        });
        c.level = ground;
        levels.insert(c.reference.clone(), ground);
    }
    moved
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

/// A report note on a door's level (its level, the line).
type DoorNote = (u8, String);

/// What [`facts`] returns.
type HubFacts = (HubInput, BTreeMap<String, u8>, Vec<DoorNote>);

/// The facts [`map_builder::hub::plan_hub`] reads (module notes, step 1),
/// the level of every exterior reference the split places, and one note per
/// door whose level the height-bounded lookup changed.
fn facts(
    inputs: &Inputs,
    mir: &Mir,
    whole: &MapRun,
    split: &map_builder::levels::LevelSplit,
    others: &[&MapRun],
    all_stems: &BTreeSet<String>,
) -> Result<HubFacts, ConvertError> {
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
    let mut door_notes: Vec<DoorNote> = Vec::new();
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
            let legacy = split.legacy_level_of_point(p).unwrap_or(0);
            if legacy != level {
                let reason = if split.level_of_point(p).is_some() {
                    "near-surface"
                } else {
                    "default"
                };
                door_notes.push((
                    level,
                    format!(
                        "level assignment: door {key} placed on level {level} ({reason}; z={:.0}; \
                         before on level {legacy})",
                        p[2]
                    ),
                ));
            }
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
    let mut other_stems: BTreeSet<String> = all_stems.clone();
    other_stems.extend(others.iter().map(|m| m.stem.clone()));
    other_stems.remove(&stem);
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
        door_notes,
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
    let below_decks: Vec<BelowDeck> = plan.hubs.iter().map(|h| h.options.below_deck).collect();
    for map in &mut plan.maps {
        let Some(h) = &map.hub else { continue };
        let below_deck = below_decks
            .get(h.hub_index)
            .copied()
            .unwrap_or(BelowDeck::Picture);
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
                    // The ground pocket's buildings painted whole (contracts
                    // 12.6, "Whole buildings"): interiors are their own maps,
                    // so on the terrain no ceiling cut; the fade reveals a
                    // walker behind a building. Overhead pieces go whole with
                    // what only holds them up (`crate::overhead`, every
                    // pocket run), so the part-wise structural filter is off:
                    // no piece is cut into parts, no stump is left. An upper
                    // pocket keeps its cut above the deck (its world below is
                    // the picture). The pocket rule only counts: a way up
                    // stays painted, its foot an exit.
                    config.structure = None;
                    if matches!(run.terrain, Terrain::Land) {
                        config.ceiling_cut_z = None;
                        config.cut_caps = false;
                    }
                    config.pocket = Some(map_slicer::Pocket {
                        walkable_hexes: walkers,
                        sealed: false,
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
            if below_deck == BelowDeck::Picture {
                // The world below as one picture: uncut, unfiltered, no
                // fade (it is all floor to the composer).
                config.ceiling_cut_z = None;
                config.structure = None;
                config.fade = false;
                config.cut_caps = false;
            }
            c.slicer_config.backdrop = Some(config);
        }
    }
    Ok(())
}

/// The arrival cutaway (contracts 12.6, "Arrival cutaway"): the corridor's
/// half width in hexes around the walk from the arrival to the way out.
pub(super) const ARRIVAL_CORRIDOR_HEXES: u32 = 1;
/// The farthest way out (in walk steps from the arrival) the corridor runs
/// to.
pub(super) const ARRIVAL_CORRIDOR_STEPS: u32 = 24;
/// A walker's figure box over a corridor hex: half its width and its height
/// above the hex centre, pixels.
pub(super) const ARRIVAL_FIGURE_HALF_WIDTH_PX: f32 = 18.0;
pub(super) const ARRIVAL_FIGURE_HEIGHT_PX: f32 = 64.0;
/// The share of the corridor's figure pixels that painted pieces in front
/// must cover for the cutaway to open it, and the least share one piece
/// must cover to be cut.
pub(super) const ARRIVAL_OCCLUSION_MAX: f64 = 0.3;
pub(super) const ARRIVAL_OCCLUDER_MIN_SHARE: f64 = 0.05;
/// The lowest cut of the cutaway, units above the floor (kerbs, steps and
/// the floor itself stay).
pub(super) const ARRIVAL_MIN_CUT_Z: f32 = 24.0;
/// `MF_HUB_ARRIVAL_CUTAWAY=off`: build without the cutaway (to measure the
/// occlusion before it).
pub const ARRIVAL_CUTAWAY_ENV: &str = "MF_HUB_ARRIVAL_CUTAWAY";

/// The arrival corridor of a pocket: the hexes within
/// [`ARRIVAL_CORRIDOR_HEXES`] of the shortest walks (over `open`) from the
/// arrival hex to every way-out hex within [`ARRIVAL_CORRIDOR_STEPS`]
/// steps, the arrival hex included.
pub(super) fn arrival_corridor(open: &[bool], arrival: i32, outs: &[i32]) -> Vec<i32> {
    let n = map_builder::walk::HEXES;
    let ok = |h: i32| {
        usize::try_from(h)
            .ok()
            .and_then(|i| open.get(i))
            .copied()
            .unwrap_or(false)
    };
    // Breadth-first over the open hexes from the arrival, with parents.
    let mut parent = vec![-1i32; n];
    let mut dist = vec![u32::MAX; n];
    let mut queue = std::collections::VecDeque::new();
    if (0..n as i32).contains(&arrival) {
        dist[arrival as usize] = 0;
        queue.push_back(arrival);
    }
    while let Some(h) = queue.pop_front() {
        let next = dist[h as usize] + 1;
        if next > ARRIVAL_CORRIDOR_STEPS {
            continue;
        }
        for m in map_builder::walk::neighbours(h) {
            if ok(m) && dist[m as usize] == u32::MAX {
                dist[m as usize] = next;
                parent[m as usize] = h;
                queue.push_back(m);
            }
        }
    }
    let mut path: BTreeSet<i32> = BTreeSet::from([arrival]);
    for &out in outs {
        // The way-out hex itself, or its nearest reached neighbour.
        let end = std::iter::once(out)
            .chain(map_builder::walk::neighbours(out))
            .filter(|h| (0..n as i32).contains(h) && dist[*h as usize] != u32::MAX)
            .min_by_key(|h| (dist[*h as usize], *h));
        let Some(mut h) = end else { continue };
        while h >= 0 {
            path.insert(h);
            h = parent[h as usize];
        }
    }
    let d = steps_from(path.iter().copied(), ARRIVAL_CORRIDOR_HEXES);
    (0..n as i32)
        .filter(|h| d[*h as usize] != u32::MAX && ok(*h))
        .collect()
}

/// A corridor hex's figure box in map screen pixels: `[x0, y0, x1, y1]`.
fn figure_box(hex: i32) -> Option<[f32; 4]> {
    let c = vault_formats::HexGrid::default().hex_center(hex).ok()?;
    let (x, y) = (c[0] as f32, c[1] as f32);
    Some([
        x - ARRIVAL_FIGURE_HALF_WIDTH_PX,
        y - ARRIVAL_FIGURE_HEIGHT_PX,
        x + ARRIVAL_FIGURE_HALF_WIDTH_PX,
        y + map_slicer::ARRIVAL_FIGURE_FOOT_PX,
    ])
}

/// The measured occlusion of a corridor on a finished elevation: of the
/// pixels of every corridor hex's figure box, how many are painted upright
/// by a group in front of that hex (depth `g + 1` with `g` above the hex),
/// and how many there are.
pub(super) fn arrival_occlusion(planes: &backdrop::Planes, corridor: &[i32]) -> (usize, usize) {
    let (mut covered, mut total) = (0usize, 0usize);
    let w = i64::from(planes.width);
    let h = i64::from(planes.height);
    for &hex in corridor {
        let Some(b) = figure_box(hex) else { continue };
        for y in b[1] as i64..b[3] as i64 {
            for x in b[0] as i64..b[2] as i64 {
                total += 1;
                let (px, py) = (
                    x - i64::from(planes.origin[0]),
                    y - i64::from(planes.origin[1]),
                );
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let at = (py * w + px) as usize;
                let depth = planes.depth.get(at).copied().unwrap_or(0);
                if planes.colour.get(at).copied().unwrap_or(0) != 0
                    && depth > 0
                    && i32::from(depth) - 1 > hex
                {
                    covered += 1;
                }
            }
        }
    }
    (covered, total)
}

/// The arrival cutaway of every hub pocket (contracts 12.6, "Arrival
/// cutaway"): the corridor from the pocket's arrival hex to its ways out
/// (portal doors and crossing exits on its level) within
/// [`ARRIVAL_CORRIDOR_STEPS`]; each painted static whose screen box, where
/// it stands in front of a corridor hex, covers at least
/// [`ARRIVAL_OCCLUDER_MIN_SHARE`] of the corridor's figure pixels is an
/// occluder; when the occluders together cover at least
/// [`ARRIVAL_OCCLUSION_MAX`], they get the slicer's local cutaway
/// (`map_slicer::ArrivalCutaway`, with cut caps on). The estimate reads the
/// pieces' boxes; `map-report.md` prints the corridor and the occlusion
/// measured on the finished planes.
pub(super) fn arrival_cutaways(plan: &mut Plan, mir: &Mir) -> Result<(), ConvertError> {
    if plan.hubs.is_empty() {
        return Ok(());
    }
    let off = std::env::var(ARRIVAL_CUTAWAY_ENV).is_ok_and(|v| v == "off");
    struct HubArrivalPoints {
        portals: Vec<(String, [f32; 3])>,
        patches: Vec<(u8, [f32; 3])>,
    }
    let per_hub: Vec<HubArrivalPoints> = plan
        .hubs
        .iter()
        .map(|state| HubArrivalPoints {
            portals: state
                .plan
                .portals
                .iter()
                .map(|p| (p.map.clone(), p.position))
                .collect(),
            patches: state
                .plan
                .patches
                .iter()
                .map(|p| (p.level, p.point))
                .collect(),
        })
        .collect();
    let mut boxes: BTreeMap<String, Option<[[f32; 3]; 2]>> = BTreeMap::new();
    for map in plan.maps.iter_mut() {
        let Some((hub_index, level)) = map.hub.as_ref().and_then(|h| Some((h.hub_index, h.level?)))
        else {
            continue;
        };
        let Some(HubArrivalPoints { portals, patches }) = per_hub.get(hub_index) else {
            continue;
        };
        let frame = map_builder::walk::Frame::new(&map.window, &map.projection).map_err(stage)?;
        let Some(arrival) = map
            .build_options
            .entrance_near
            .and_then(|[x, y]| frame.hex_of_source(f64::from(x), f64::from(y)))
        else {
            continue;
        };
        let keep: BTreeSet<String> = map
            .build_options
            .interactive
            .iter()
            .chain(map.build_options.hidden.iter())
            .cloned()
            .collect();
        let up = map.projection.screen_vectors()[2];
        let storey = map.projection.storey_units();
        let stem = map.stem.clone();
        let Some(run) = map.runs.first_mut() else {
            continue;
        };
        let mut open = vec![false; map_builder::walk::HEXES];
        for h in run.slicer_config.landmark_walkers.iter().flatten() {
            if let Some(slot) = usize::try_from(*h).ok().and_then(|i| open.get_mut(i)) {
                *slot = true;
            }
        }
        let outs: Vec<i32> = portals
            .iter()
            .filter(|(m, _)| *m == stem)
            .map(|(_, p)| *p)
            .chain(patches.iter().filter(|(l, _)| *l == level).map(|(_, p)| *p))
            .filter_map(|p| frame.hex_of_source(f64::from(p[0]), f64::from(p[1])))
            .collect();
        let corridor = arrival_corridor(&open, arrival, &outs);
        let figures: Vec<(i32, [f32; 4])> = corridor
            .iter()
            .filter_map(|h| figure_box(*h).map(|b| (*h, b)))
            .collect();
        // The figure pixels as one mask over their bounding rectangle.
        let Some(bound) = figures.iter().map(|(_, b)| *b).reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        }) else {
            continue;
        };
        let (bx, by) = (bound[0].floor() as i64, bound[1].floor() as i64);
        let bw = (bound[2].ceil() as i64 - bx).max(1) as usize;
        let bh = (bound[3].ceil() as i64 - by).max(1) as usize;
        // Per mask pixel: the lowest corridor hex whose figure holds it
        // (the piece must stand in front of that hex).
        let mut owner = vec![i32::MAX; bw * bh];
        for (hex, b) in &figures {
            for y in b[1] as i64..b[3] as i64 {
                for x in b[0] as i64..b[2] as i64 {
                    let at = (y - by) as usize * bw + (x - bx) as usize;
                    owner[at] = owner[at].min(*hex);
                }
            }
        }
        let total = owner.iter().filter(|o| **o != i32::MAX).count();
        let mut covered = vec![false; bw * bh];
        let mut occluders = BTreeSet::new();
        for r in &run.references {
            let key = r.form.to_string();
            if keep.contains(&key)
                || !matches!(r.base_kind.as_deref(), Some("STAT" | "SCOL" | "MSTT"))
            {
                continue;
            }
            let Some(hash) = r.mesh.as_ref() else {
                continue;
            };
            let local = *boxes
                .entry(hash.clone())
                .or_insert_with(|| mir.mesh(hash).ok().and_then(|m| super::mesh_box(&m)));
            let Some(local) = local else { continue };
            let b = super::placed_box(local, &r.transform.matrix());
            // Its screen rectangle (heights from its own bottom: the floor
            // it stands on) and the frontmost hex of its foot.
            let mut rect = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            let mut front = i32::MIN;
            for c in 0..8 {
                let x = b[c & 1][0];
                let y = b[(c >> 1) & 1][1];
                let z = b[(c >> 2) & 1][2] - b[0][2];
                let g = frame.screen_of_tile(frame.tile_of_source(f64::from(x), f64::from(y)));
                let px = g[0] as f32 + up[0] * z / storey;
                let py = g[1] as f32 + up[1] * z / storey;
                rect = [
                    rect[0].min(px),
                    rect[1].min(py),
                    rect[2].max(px),
                    rect[3].max(py),
                ];
                if c < 4
                    && let Some(h) = frame.hex_of_source(f64::from(x), f64::from(y))
                {
                    front = front.max(h);
                }
            }
            let x0 = (rect[0].floor() as i64).max(bx);
            let y0 = (rect[1].floor() as i64).max(by);
            let x1 = (rect[2].ceil() as i64).min(bx + bw as i64);
            let y1 = (rect[3].ceil() as i64).min(by + bh as i64);
            let mut own = 0usize;
            let mut cells = Vec::new();
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = (y - by) as usize * bw + (x - bx) as usize;
                    if owner[at] != i32::MAX && front > owner[at] {
                        own += 1;
                        cells.push(at);
                    }
                }
            }
            if total > 0 && own as f64 >= ARRIVAL_OCCLUDER_MIN_SHARE * total as f64 {
                occluders.insert(key);
                for at in cells {
                    covered[at] = true;
                }
            }
        }
        let share = if total == 0 {
            0.0
        } else {
            covered.iter().filter(|c| **c).count() as f64 / total as f64
        };
        let opens = !off && share >= ARRIVAL_OCCLUSION_MAX && !occluders.is_empty();
        map.split_lines.push(format!(
            "arrival corridor of {}: {} hexes from the arrival hex {arrival} to {} ways out; \
             estimated occlusion {:.1} % by {} pieces in front (cutaway at {:.0} %): {}",
            run.label,
            corridor.len(),
            outs.len(),
            100.0 * share,
            occluders.len(),
            100.0 * ARRIVAL_OCCLUSION_MAX,
            if off {
                format!("off ({ARRIVAL_CUTAWAY_ENV}=off)")
            } else if opens {
                "opened".to_owned()
            } else {
                "not needed".to_owned()
            }
        ));
        run.arrival_corridor = corridor.clone();
        if opens && let Some(config) = run.slicer_config.backdrop.as_mut() {
            config.cut_caps = true;
            config.arrival_cutaway = Some(map_slicer::ArrivalCutaway {
                hexes: corridor,
                references: occluders,
                half_width_px: ARRIVAL_FIGURE_HALF_WIDTH_PX,
                figure_px: ARRIVAL_FIGURE_HEIGHT_PX,
                min_cut_z: ARRIVAL_MIN_CUT_Z,
            });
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
pub(super) fn joins(plan: &Plan, hub_index: usize) -> Result<Joins, ConvertError> {
    let mut out = Joins::default();
    let Some(state) = plan.hubs.get(hub_index) else {
        return Ok(out);
    };
    let mut grounds: Vec<Ground> = Vec::new();
    let mut stranded: Vec<(String, String, u8, [f32; 3])> = Vec::new();
    for (m, map) in plan.maps.iter().enumerate() {
        let Some(level) = map
            .hub
            .as_ref()
            .filter(|h| h.hub_index == hub_index)
            .and_then(|h| h.level)
        else {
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
                    // The audit: how far its ground lies from the reached
                    // ground, how large it is, and whether a door of the
                    // hub stands on it (a way in the town map could take).
                    let reached: Vec<i32> = (0..map_builder::walk::HEXES as i32)
                        .filter(|h| ground.part[*h as usize] == Some(main))
                        .collect();
                    let d = steps_from(reached, u32::MAX - 1);
                    let size = ground.part.iter().filter(|p| **p == Some(perch)).count();
                    let gap = (0..map_builder::walk::HEXES)
                        .filter(|i| ground.part[*i] == Some(perch))
                        .map(|i| d[i])
                        .min()
                        .unwrap_or(u32::MAX);
                    let door_on = state
                        .plan
                        .doors
                        .iter()
                        .filter(|d| d.level == level)
                        .any(|d| {
                            position.get(&d.reference).is_some_and(|q| {
                                ground
                                    .frame
                                    .hex_of_source(f64::from(q[0]), f64::from(q[1]))
                                    .and_then(|h| ground.near(h))
                                    == Some(perch)
                            })
                        });
                    out.notes.push(format!(
                        "`{}`: {name} (hex {hex}) stands on ground the entrance does not reach, \
                         more than {} steps from it: no ladder ({}); audit: its ground is {size} \
                         walkable hexes, {gap} steps across non-walkable hexes from the reached \
                         ground, {}; not connected to a built pocket, left where it is",
                        map.stem,
                        LADDER_MAX_HEXES + 2 * LADDER_INSET,
                        if joined_before {
                            "the levels pass joins them; the painted walls or blocked hexes cut it"
                        } else {
                            "apart in the levels pass too: no navmesh joins them on this level"
                        },
                        if door_on {
                            "a door of the hub stands on it but leads in only from elsewhere"
                        } else {
                            "no door of the hub on it"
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
pub(super) fn apply_moves(plan: &mut Plan, hub_index: usize, moved: &[(String, u8)]) {
    let Some(state) = plan.hubs.get_mut(hub_index) else {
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
        let Some(h) = map.hub.as_mut().filter(|h| h.hub_index == hub_index) else {
            continue;
        };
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

/// The picture beneath an upper pocket's deck (`BelowDeck::Picture`):
/// `below` (the level below composed alone) laid flat, every pixel depth
/// 0 and no fade, so nothing below a walkway can hide a walker on it, with
/// the deck's drop shadow: a pixel of `below` within [`DECK_SHADOW_PX`]
/// under a pixel the pocket paints itself (`own`, its ground and statics
/// over one canvas) is darkened by [`DECK_SHADOW_STRENGTH`].
pub(super) fn below_deck_picture(
    below: &mut backdrop::Planes,
    own: &[&backdrop::Planes],
    palette: &PaletteMap,
) {
    let (w, h) = (below.width as usize, below.height as usize);
    below.depth = Vec::new();
    below.fade = Vec::new();
    // The pocket's own painted pixels on `below`'s canvas.
    let mut deck = vec![false; w * h];
    for p in own {
        for (at, c) in p.colour.iter().enumerate() {
            if *c == 0 {
                continue;
            }
            let x = i64::from(p.origin[0]) + (at % p.width as usize) as i64
                - i64::from(below.origin[0]);
            let y = i64::from(p.origin[1]) + (at / p.width as usize) as i64
                - i64::from(below.origin[1]);
            if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                deck[y as usize * w + x as usize] = true;
            }
        }
    }
    let mut memo: BTreeMap<u8, u8> = BTreeMap::new();
    for x in 0..w {
        let mut since = usize::MAX;
        for y in 0..h {
            let at = y * w + x;
            if deck[at] {
                since = 0;
                continue;
            }
            since = since.saturating_add(1);
            let c = below.colour[at];
            if c == 0 || since > DECK_SHADOW_PX {
                continue;
            }
            below.colour[at] = *memo.entry(c).or_insert_with(|| {
                let k = 1.0 - DECK_SHADOW_STRENGTH;
                let rgb = palette.colour(c).map(|v| (f32::from(v) * k).round() as u8);
                let n = palette.nearest(rgb);
                if n == 0 { c } else { n }
            });
        }
    }
}

/// Fills the pixels of `image` (a ground image) that no land covers with
/// the land mirrored across the nearest covered pixel (reflected again,
/// up to [`FILL_REFLECTIONS`] times, while the reflection still falls on
/// no land), else that pixel's colour, and softens the seam: the pixels
/// within [`FILL_FEATHER_PX`] of the land's edge, on both sides, take the
/// mean colour of their 5 by 5 neighbourhood (contracts 12.6, "No
/// background"). The canvas of a pocket shows no flat fill where the
/// worldspace's land ends or where the flattened view looks past it.
/// `covered` says which pixels hold land. Returns the pixels left unfilled
/// (none when any pixel is covered).
pub(super) fn fill_beyond_land(
    image: &mut [u8],
    covered: &[bool],
    width: usize,
    palette: &quantize::PaletteMap,
) -> usize {
    if width == 0 {
        return 0;
    }
    let height = image.len() / width;
    let len = image.len();
    // Two-pass nearest propagation (chamfer 1, 1): each pixel takes the
    // source of its nearest pixel of the other kind (the covered for an
    // uncovered pixel, the uncovered for a covered one), and its distance.
    let nearest = |of: &dyn Fn(usize) -> bool| -> Vec<Option<(usize, u32)>> {
        let mut src: Vec<Option<(usize, u32)>> =
            (0..len).map(|at| of(at).then_some((at, 0))).collect();
        let relax = |src: &mut Vec<Option<(usize, u32)>>, at: usize, from: usize| {
            if let Some((s, d)) = src[from]
                && src[at].is_none_or(|(_, e)| d + 1 < e)
            {
                src[at] = Some((s, d + 1));
            }
        };
        for y in 0..height {
            for x in 0..width {
                let at = y * width + x;
                if x > 0 {
                    relax(&mut src, at, at - 1);
                }
                if y > 0 {
                    relax(&mut src, at, at - width);
                }
            }
        }
        for y in (0..height).rev() {
            for x in (0..width).rev() {
                let at = y * width + x;
                if x + 1 < width {
                    relax(&mut src, at, at + 1);
                }
                if y + 1 < height {
                    relax(&mut src, at, at + width);
                }
            }
        }
        src
    };
    let land = nearest(&|at| covered[at]);
    let source = image.to_vec();
    let mut unfilled = 0usize;
    for at in 0..image.len() {
        if covered[at] {
            continue;
        }
        let Some((first, _)) = land[at] else {
            unfilled += 1;
            continue;
        };
        // Reflect across the nearest land until the reflection is land.
        let mut q = at;
        let mut found = None;
        for _ in 0..FILL_REFLECTIONS {
            let Some((s, _)) = land[q] else { break };
            let (px, py) = ((q % width) as i64, (q / width) as i64);
            let (sx, sy) = ((s % width) as i64, (s / width) as i64);
            let (rx, ry) = (2 * sx - px, 2 * sy - py);
            if rx < 0 || ry < 0 || rx as usize >= width || ry as usize >= height {
                break;
            }
            let r = ry as usize * width + rx as usize;
            if covered[r] {
                found = Some(r);
                break;
            }
            if r == q {
                break;
            }
            q = r;
        }
        image[at] = source[found.unwrap_or(first)];
    }
    // The seam, feathered.
    if FILL_FEATHER_PX > 0 && unfilled < image.len() {
        let edge = nearest(&|at| !covered[at]);
        let filled = image.to_vec();
        let band = |at: usize| -> bool {
            let d = if covered[at] { edge[at] } else { land[at] };
            d.is_some_and(|(_, d)| (1..=FILL_FEATHER_PX).contains(&d))
        };
        for (at, pixel) in image.iter_mut().enumerate() {
            if !band(at) {
                continue;
            }
            let (x, y) = ((at % width) as i64, (at / width) as i64);
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for dy in -2..=2i64 {
                for dx in -2..=2i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx as usize >= width || ny as usize >= height {
                        continue;
                    }
                    let c = palette.colour(filled[ny as usize * width + nx as usize]);
                    for k in 0..3 {
                        sum[k] += u32::from(c[k]);
                    }
                    n += 1;
                }
            }
            let mean = sum.map(|v| ((v + n / 2) / n) as u8);
            let index = palette.nearest(mean);
            if index != 0 {
                *pixel = index;
            }
        }
    }
    unfilled
}

/// [`fill_beyond_land`]: most reflections tried for one pixel, and the
/// seam's half width in pixels.
pub(super) const FILL_REFLECTIONS: usize = 6;
pub(super) const FILL_FEATHER_PX: u32 = 3;

/// The camera box in map screen pixels `[x0, y0, x1, y1]` (end
/// exclusive): the hex centres inside the view border (the camera's
/// limits), grown by [`CAMERA_HALF_VIEW`].
pub(super) fn camera_box() -> [i64; 4] {
    let grid = vault_formats::HexGrid::default();
    let mut b = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for hex in 0..map_builder::walk::HEXES as i32 {
        if !map_builder::inside_view_border(hex) {
            continue;
        }
        if let Ok(c) = grid.hex_center(hex) {
            b = [
                b[0].min(c[0]),
                b[1].min(c[1]),
                b[2].max(c[0]),
                b[3].max(c[1]),
            ];
        }
    }
    [
        b[0] - CAMERA_HALF_VIEW[0],
        b[1] - CAMERA_HALF_VIEW[1],
        b[2] + CAMERA_HALF_VIEW[0] + 1,
        b[3] + CAMERA_HALF_VIEW[1] + 1,
    ]
}

/// Half the widest view a player sees around the camera (a 1138 by 507
/// widescreen world view), pixels.
pub(super) const CAMERA_HALF_VIEW: [i64; 2] = [569, 254];

/// The flat-fill pixels of a finished elevation inside `inside` (a
/// [`camera_box`]): painted nothing (colour 0), or floor (depth 0) over a
/// ground pixel that shows no land (the fallback colour). 0 expected on a
/// hub pocket.
pub(super) fn flat_fill_pixels(
    planes: &backdrop::Planes,
    ground: Option<&map_terrain::GroundImage>,
    inside: &[i64; 4],
) -> usize {
    let w = planes.width as i64;
    let mut n = 0usize;
    for (at, &colour) in planes.colour.iter().enumerate() {
        let p = [
            i64::from(planes.origin[0]) + at as i64 % w,
            i64::from(planes.origin[1]) + at as i64 / w,
        ];
        if p[0] < inside[0] || p[1] < inside[1] || p[0] >= inside[2] || p[1] >= inside[3] {
            continue;
        }
        if colour == 0 {
            n += 1;
            continue;
        }
        if planes.depth.get(at).copied().unwrap_or(0) != 0 {
            continue;
        }
        let bare = ground.is_some_and(|g| {
            let (gx, gy) = (p[0] - i64::from(g.origin[0]), p[1] - i64::from(g.origin[1]));
            gx >= 0
                && gy >= 0
                && gx < i64::from(g.width)
                && gy < i64::from(g.height)
                && g.no_land[(gy * i64::from(g.width) + gx) as usize]
        });
        n += usize::from(bare);
    }
    n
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
    // No patch before a door that is hidden at the start.
    let hidden = |door: &str| {
        let mut own = built.objects.iter().filter(|o| o.reference == door);
        own.any(|o| o.hidden)
    };
    for l in built.links.iter().filter(|l| !hidden(&l.from)) {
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

/// The structures holding a door at `p` (the overhead rule's portal
/// exemption, `crate::overhead::Piece::whole`): pieces taller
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

/// The convex hull of `points` (counter-clockwise), each corner moved
/// `margin` away from the hull's centroid; `None` for fewer than three
/// distinct points or a flat set.
pub(super) fn region_hull(points: &[[f32; 2]], margin: f32) -> Option<Vec<[f32; 2]>> {
    let mut p: Vec<[f32; 2]> = points
        .iter()
        .copied()
        .filter(|q| q[0].is_finite() && q[1].is_finite())
        .collect();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return None;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        f64::from(a[0] - o[0]) * f64::from(b[1] - o[1])
            - f64::from(a[1] - o[1]) * f64::from(b[0] - o[0])
    };
    let mut hull: Vec<[f32; 2]> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f32; 2]>> = if pass == 0 {
            Box::new(p.iter())
        } else {
            Box::new(p.iter().rev())
        };
        for q in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], *q) <= 0.0
            {
                hull.pop();
            }
            hull.push(*q);
        }
        hull.pop();
    }
    if hull.len() < 3 {
        return None;
    }
    let n = hull.len() as f32;
    let c = [
        hull.iter().map(|q| q[0]).sum::<f32>() / n,
        hull.iter().map(|q| q[1]).sum::<f32>() / n,
    ];
    Some(
        hull.into_iter()
            .map(|q| {
                let d = [q[0] - c[0], q[1] - c[1]];
                let l = d[0].hypot(d[1]).max(1e-3);
                [q[0] + d[0] / l * margin, q[1] + d[1] / l * margin]
            })
            .collect(),
    )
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
    logic_only: bool,
) -> Result<(TownMap, Vec<String>), ConvertError> {
    let mut meshes: BTreeMap<String, Option<nif::StaticMesh>> = BTreeMap::new();
    let mut placed: Vec<(String, [[f32; 4]; 3], u32)> = Vec::new();
    // A logic-only build (`crate::logic_only`) draws no model and no land:
    // a flat frame, its markers placed by the same rule.
    for (k, r) in state.references.iter().enumerate().filter(|_| !logic_only) {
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
    // Outlines: an interior's entrance only, its structures chosen by the
    // renderer (`EntranceOutline::Owner`: the structures owning the
    // entrance at its anchor); the region holds every entrance's anchor.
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
            outlined.push([anchor[0], anchor[1], anchor[0], anchor[1]]);
            TownEntrance {
                anchor,
                outline: if interior {
                    EntranceOutline::Owner
                } else {
                    EntranceOutline::None
                },
            }
        })
        .collect();
    // The region: the ground the start pocket's entrance reaches (all of
    // its level's samples when the joins found none) and every entrance's
    // anchor: the town the player arrives in and every place the town map
    // leads to, not a shore or a ruin another pocket's level also walks.
    // With a vignette (or no exterior) the start pocket is the plaza, so its
    // reach would frame the plaza alone: the town is the ground level's
    // whole walk there.
    let built: BTreeSet<u8> = state.plan.pockets.iter().map(|p| p.level).collect();
    let reduced = matches!(
        state.options.exterior,
        ExteriorMode::Vignette | ExteriorMode::None
    );
    let samples: Vec<&[[f64; 2]]> = state
        .samples
        .iter()
        .filter(|(l, _)| **l == state.start)
        .map(|(l, s)| {
            state
                .reached
                .get(l)
                .filter(|r| !r.is_empty() && !reduced)
                .map_or(s.as_slice(), Vec::as_slice)
        })
        .collect();
    let b = town_region(&samples, &outlined, REGION_MARGIN.max(state.spacing as f32))
        .ok_or_else(|| stage("hub: no walkable ground for the town picture"))?;
    // The region polygon: the convex hull of those samples and anchors,
    // each corner pushed out by the margin (a long diagonal hull frames a
    // ship, where its box would take in the shore beside it).
    let mut points: Vec<[f32; 2]> = samples
        .iter()
        .flat_map(|s| s.iter())
        .map(|p| [p[0] as f32, p[1] as f32])
        .collect();
    points.extend(outlined.iter().map(|o| [o[0], o[1]]));
    let region = region_hull(&points, REGION_MARGIN.max(state.spacing as f32))
        .unwrap_or_else(|| vec![[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]);
    // Markers at least a triangle's width apart (the engine's is 25 by 13),
    // moved up to 40 pixels: entrances arrived at through one door (a
    // market and the decks under it) would otherwise sit on each other.
    let options = TownMapOptions {
        marker_spacing_px: MARKER_SPACING_PX,
        marker_max_shift_px: MARKER_MAX_SHIFT_PX,
        ..TownMapOptions::default()
    };
    let reach = options.land_context;
    let land = (!logic_only)
        .then(|| {
            map_terrain::land_raster(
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
            .ok()
        })
        .flatten();
    let textures = Textures {
        mir,
        cache: Default::default(),
    };
    // The walk (contracts 12.6, "Town picture"): the same samples, cut at
    // their necks by the renderer into town units around the entrances.
    let walk_samples: Vec<[f32; 2]> = samples
        .iter()
        .flat_map(|s| s.iter())
        .map(|p| [p[0] as f32, p[1] as f32])
        .collect();
    let town = map_slicer::townmap::render_town_map_with_walk(
        &TownMapInput {
            pieces: &pieces,
            land: land.as_ref(),
            region: &region,
            entrances: &entrances,
            textures: &textures,
        },
        Some(&map_slicer::townmap::TownWalk {
            samples: &walk_samples,
            spacing: state.spacing as f32,
        }),
        palette_map,
        &options,
    )
    .map_err(|e| stage(format!("hub: town picture: {e}")))?;
    let mut lines = vec![format!(
        "town picture: {} pieces, region {:.0} by {:.0} units (the walkable ground the start \
         pocket's entrance reaches, of {} pockets, and {} entrance anchors, {:.0} units \
         around), {} structures outlined, land {}",
        pieces.len(),
        b[2] - b[0],
        b[3] - b[1],
        built.len(),
        outlined.len(),
        REGION_MARGIN.max(state.spacing as f32),
        town.outlines
            .iter()
            .map(|o| o.structures.len())
            .sum::<usize>(),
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
        .hubs
        .first()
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
    let (town, picture_lines) = town_picture(mir, state, &report, palette_map, inputs.logic_only)?;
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

/// Rendered hub town pictures and world-finish entries for a whole-world layer.
#[derive(Default)]
pub(super) struct WorldHubsDone {
    pub(super) hubs: Vec<crate::world::WorldHubFinish>,
    pub(super) previews: Vec<(TownMap, String)>,
}

/// Renders and registers per-area town pictures and entrances for every hub
/// built inside a rendered whole-world layer (`!inputs.logic_only`).
pub(super) fn finish_world_hubs(
    inputs: &Inputs,
    mir: &Mir,
    plan: &Plan,
    built: &mut map_builder::BuiltLayer,
    palette_map: &PaletteMap,
) -> Result<WorldHubsDone, ConvertError> {
    if plan.hubs.is_empty() {
        return Ok(WorldHubsDone::default());
    }
    let base_list = inputs.f2_file(emit::townmap::INTERFACE_LIST)?;
    let mut used_codes: BTreeSet<String> = [crate::world::PICTURE_CODE.to_owned()]
        .into_iter()
        .collect();
    let mut finished = Vec::new();
    let mut previews = Vec::new();
    for state in &plan.hubs {
        let report = state.plan.finish(&built.maps);
        let mut lines = state.lines.clone();
        let (town, picture_lines) = town_picture(mir, state, &report, palette_map, false)?;
        lines.extend(picture_lines);
        let base_code: String = state
            .stem
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .take(5)
            .collect();
        let base_code = if base_code.is_empty() {
            "hub".to_owned()
        } else {
            base_code
        };
        let mut code = base_code.clone();
        let mut suffix = 2u32;
        while !used_codes.insert(code.clone()) {
            let s = suffix.to_string();
            let prefix_len = 5usize.saturating_sub(s.len());
            let prefix: String = base_code.chars().take(prefix_len).collect();
            code = format!("{prefix}{s}");
            suffix += 1;
        }
        let fill = town.indexed.first().copied().unwrap_or(0);
        let picture = emit::townmap::add_town_picture(
            &mut built.layer,
            &base_list,
            &code,
            &town.indexed,
            fill,
        )
        .map_err(stage)?;
        lines.push(format!(
            "hub `{}` town picture `{}` ({} by {}), interface row {}",
            state.stem,
            picture.path,
            emit::townmap::PICTURE_SIZE[0],
            emit::townmap::PICTURE_SIZE[1],
            picture.row
        ));
        let entrances: Vec<crate::world::WorldHubEntrance> = report
            .entrances
            .iter()
            .zip(&town.markers)
            .map(|(e, m)| {
                let [x, y] = marker_anchor(m.placed_px);
                let stem = e
                    .file
                    .trim_start_matches("maps/")
                    .trim_end_matches(".map")
                    .to_owned();
                crate::world::WorldHubEntrance {
                    map_number: e.map_number,
                    stem,
                    x,
                    y,
                    label: e.label.clone(),
                    elevation: i32::from(e.elevation),
                    hex: e.hex,
                    orientation: i32::from(e.orientation),
                }
            })
            .collect();
        let pocket_stems: Vec<String> = state.plan.pockets.iter().map(|p| p.stem.clone()).collect();
        finished.push(crate::world::WorldHubFinish {
            exterior_stem: state.stem.clone(),
            picture_row: picture.row,
            picture_path: picture.path,
            pocket_stems,
            entrances,
            lines,
        });
        previews.push((town, state.stem.clone()));
    }
    Ok(WorldHubsDone {
        hubs: finished,
        previews,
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
    let name = plan.hubs.first().map_or("?", |h| h.name.as_str());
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
    if let Some(state) = plan.hubs.first().filter(|h| !h.relocated.is_empty()) {
        out.push_str("## Moved down to the ground pocket (upper_levels = \"relocate\")\n\n");
        out.push_str("| Reference | Name | Kind | From level | To hex | Moved (about, hexes) |\n|---|---|---|---:|---:|---:|\n");
        let frame = plan
            .maps
            .first()
            .and_then(|m| map_builder::walk::Frame::new(&m.window, &m.projection).ok());
        let grid = vault_formats::HexGrid::default();
        for r in &state.relocated {
            let at = done
                .report
                .reach
                .iter()
                .find(|x| x.reference == r.reference)
                .and_then(|x| x.at);
            let from = frame
                .as_ref()
                .and_then(|f| f.hex_of_source(f64::from(r.position[0]), f64::from(r.position[1])));
            let moved = match (from, at) {
                (Some(a), Some((_, b))) => match (grid.hex_center(a), grid.hex_center(b)) {
                    (Ok(p), Ok(q)) => format!(
                        "{:.0}",
                        ((p[0] - q[0]) as f64).hypot(2.0 * (p[1] - q[1]) as f64) / 32.0
                    ),
                    _ => "-".into(),
                },
                _ => "-".into(),
            };
            out.push_str(&format!(
                "| `{}` | {} | {:?} | {} | {} | {moved} |\n",
                r.reference,
                r.name,
                r.kind,
                r.from_level,
                at.map_or("not placed".to_owned(), |(_, h)| h.to_string())
            ));
        }
        let dropped: Vec<&str> = state
            .plan
            .doors
            .iter()
            .filter(|d| d.fate == map_builder::hub::DoorFate::LevelSkipped)
            .map(|d| d.reference.as_str())
            .collect();
        out.push_str(&format!(
            "\nDoors of upper levels not built ({}): {}\n\n",
            dropped.len(),
            dropped.join(", ")
        ));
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
    fn the_picture_below_a_deck_is_flat_and_the_deck_casts_a_shadow() {
        let palette =
            vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
        let map = PaletteMap::try_new(&palette).unwrap();
        let (w, h) = (40u32, 40u32);
        let n = (w * h) as usize;
        // The level below: upright everywhere (a shack, a bomb), faded.
        let mut below = backdrop::Planes {
            origin: [0, 0],
            width: w,
            height: h,
            colour: vec![200; n],
            depth: vec![500; n],
            fade: vec![1; n],
        };
        // The deck: rows 0 to 9.
        let deck = backdrop::Planes {
            origin: [0, 0],
            width: w,
            height: 10,
            colour: vec![30; (w * 10) as usize],
            depth: Vec::new(),
            fade: Vec::new(),
        };
        below_deck_picture(&mut below, &[&deck], &map);
        // Depth 0 everywhere below the deck, no fade: nothing hides a walker.
        assert!(below.depth.is_empty() && below.fade.is_empty());
        // The shadow: the rows just under the deck are darker, then not.
        let at = |x: usize, y: usize| below.colour[y * w as usize + x];
        let lum = |c: u8| map.colour(c).iter().map(|v| u32::from(*v)).sum::<u32>();
        assert!(lum(at(5, 11)) < lum(200));
        assert_eq!(at(5, 10 + DECK_SHADOW_PX + 2), 200);
        // The composer draws the picture only where the pocket paints
        // nothing: the deck's pixels stay on top (`backdrop::compose`'s
        // lower rule), and walkability never reads the picture.
    }

    #[test]
    fn the_canvas_beyond_the_land_takes_the_nearest_land() {
        let palette =
            vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
        let map = quantize::PaletteMap::new(&palette);
        // 12 by 2: land in the first two columns, the flat fill (99) beyond.
        let w = 12;
        let mut image: Vec<u8> = (0..2 * w)
            .map(|at| match at % w {
                0 => 7,
                1 => 8,
                _ => 99,
            })
            .collect();
        let covered: Vec<bool> = (0..2 * w).map(|at| at % w < 2).collect();
        assert_eq!(fill_beyond_land(&mut image, &covered, w, &map), 0);
        // Past the feathered seam every pixel is the land, reflected.
        let far = FILL_FEATHER_PX as usize + 2;
        for at in 0..2 * w {
            if at % w >= far {
                assert!(matches!(image[at], 7 | 8), "{at}: {image:?}");
            }
        }
        // Nothing covered: all left; all covered: no change.
        let mut none = vec![99, 99, 99];
        assert_eq!(fill_beyond_land(&mut none, &[false; 3], 3, &map), 3);
        let mut same = vec![1, 2, 3];
        assert_eq!(fill_beyond_land(&mut same, &[true, true, true], 3, &map), 0);
        assert_eq!(same, vec![1, 2, 3]);
    }

    #[test]
    fn flat_fill_counts_unpainted_and_bare_floor_pixels_in_the_box() {
        // 4 by 1 planes at (10, 0): painted, nothing, floor over no land,
        // upright over no land.
        let planes = backdrop::Planes {
            origin: [10, 0],
            width: 4,
            height: 1,
            colour: vec![5, 0, 6, 7],
            depth: vec![0, 0, 0, 3],
            fade: Vec::new(),
        };
        let mut ground = map_terrain::GroundImage {
            origin: [10, 0],
            width: 4,
            height: 1,
            indexed: vec![1; 4],
            no_land: vec![false, false, true, true],
            stats: map_terrain::GroundStats::default(),
        };
        let all = [0, 0, 100, 100];
        assert_eq!(flat_fill_pixels(&planes, Some(&ground), &all), 2);
        // Outside the box nothing counts.
        assert_eq!(flat_fill_pixels(&planes, Some(&ground), &[12, 0, 13, 1]), 1);
        assert_eq!(flat_fill_pixels(&planes, Some(&ground), &[0, 5, 100, 6]), 0);
        // Filled from the land: only the unpainted pixel is left.
        let mut indexed = ground.indexed.clone();
        let covered: Vec<bool> = ground.no_land.iter().map(|b| !b).collect();
        let palette =
            vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
        let map = quantize::PaletteMap::new(&palette);
        assert_eq!(fill_beyond_land(&mut indexed, &covered, 4, &map), 0);
        ground.no_land = vec![false; 4];
        assert_eq!(flat_fill_pixels(&planes, Some(&ground), &all), 1);
        // The camera box holds the view border's hexes and half a view.
        let b = camera_box();
        assert!(b[0] < b[2] && b[1] < b[3]);
    }

    #[test]
    fn relocate_keeps_the_ground_level_and_moves_upper_content_down() {
        use map_builder::hub::{HubContent, HubDoor, HubLevel};
        let level = |l: u8| HubLevel {
            level: l,
            samples: vec![[0.0, 0.0]],
            height: 0.0,
        };
        let content = |r: &str, kind: ContentKind, l: u8| HubContent {
            reference: r.into(),
            name: r.into(),
            kind,
            level: l,
            position: [0.0, 0.0, 100.0 * f32::from(l)],
        };
        let mut input = HubInput {
            levels: vec![level(0), level(1)],
            exterior_cells: BTreeSet::from(["town".to_owned()]),
            doors: vec![HubDoor {
                reference: "gate".into(),
                level: 0,
                position: [0.0; 3],
                target_cell: "world".into(),
                target_interior: false,
                partner: None,
            }],
            content: vec![
                content("guard", ContentKind::Person, 1),
                content("leak", ContentKind::Script, 1),
                content("rat", ContentKind::Creature, 1),
                content("sheriff", ContentKind::Person, 0),
            ],
            ..HubInput::default()
        };
        let mut levels = BTreeMap::from([("guard".to_owned(), 1u8), ("rat".to_owned(), 1)]);
        assert_eq!(ground_level(&input), 0);
        let moved = relocate_input(&mut input, &mut levels);
        // One level left: the planner builds one pocket.
        assert_eq!(input.levels.len(), 1);
        let names: Vec<&str> = moved.iter().map(|m| m.reference.as_str()).collect();
        assert_eq!(
            names,
            ["guard", "leak"],
            "creatures stay, ground content is not moved"
        );
        assert!(
            input
                .content
                .iter()
                .filter(|c| c.reference != "rat")
                .all(|c| c.level == 0)
        );
        assert_eq!(levels["guard"], 0);
        assert_eq!(levels["rat"], 1);
    }

    #[test]
    fn auto_relocates_an_open_ground_with_the_way_out_and_keeps_pockets_under_a_deck() {
        use map_builder::hub::{HubDoor, HubLevel};
        // A row of samples 64 apart from x0 to x1 at height h.
        let row = |l: u8, x0: f64, x1: f64| HubLevel {
            level: l,
            samples: (0..)
                .map(|i| x0 + 64.0 * f64::from(i))
                .take_while(|x| *x <= x1)
                .map(|x| [x, 0.0])
                .collect(),
            height: 100.0 * f32::from(l),
        };
        let gate = |l: u8| HubDoor {
            reference: "gate".into(),
            level: l,
            position: [0.0; 3],
            target_cell: "world".into(),
            target_interior: false,
            partner: None,
        };
        // A town on open ground with a gate at ground level and a small
        // deck over one end: relocate.
        let town = HubInput {
            levels: vec![row(0, 0.0, 6400.0), row(1, 0.0, 640.0)],
            exterior_cells: BTreeSet::from(["town".to_owned()]),
            doors: vec![gate(0)],
            ..HubInput::default()
        };
        let share = overhead_share(&town, 0, 64.0);
        assert!(share > 0.0 && share <= AUTO_MAX_OVERHEAD_SHARE, "{share}");
        let (choice, line) = choose_upper_levels(&town, 64.0);
        assert_eq!(choice, UpperLevels::Relocate, "{line}");
        assert_eq!(start_level(&town, 64.0), 0);
        // A ship: a walkway at the water under a deck that covers it, no
        // door out of the town: pockets, starting on the open deck.
        let ship = HubInput {
            levels: vec![row(0, 0.0, 1280.0), row(1, -640.0, 3200.0)],
            exterior_cells: BTreeSet::from(["town".to_owned()]),
            ..HubInput::default()
        };
        assert!(overhead_share(&ship, 0, 64.0) > AUTO_MAX_OVERHEAD_SHARE);
        assert_eq!(overhead_share(&ship, 1, 64.0), 0.0);
        let (choice, line) = choose_upper_levels(&ship, 64.0);
        assert_eq!(choice, UpperLevels::Pockets, "{line}");
        assert_eq!(start_level(&ship, 64.0), 1);
        // A small landing above the deck (under a tenth of the largest
        // level) is never the start, though nothing covers it.
        let landed = HubInput {
            levels: vec![
                row(0, 0.0, 1280.0),
                row(1, -640.0, 3200.0),
                row(2, 0.0, 192.0),
            ],
            ..ship.clone()
        };
        assert_eq!(overhead_share(&landed, 2, 64.0), 0.0);
        assert_eq!(start_level(&landed, 64.0), 1);
        // The same ship with its way out at the water: pockets still (the
        // walkway is covered), the start at the way out.
        let moored = HubInput {
            doors: vec![gate(0)],
            ..ship.clone()
        };
        assert_eq!(choose_upper_levels(&moored, 64.0).0, UpperLevels::Pockets);
        assert_eq!(start_level(&moored, 64.0), 0);
    }

    #[test]
    fn upper_levels_override_applies_and_refuses_unknown_text() {
        let o = HubOptions::default();
        assert_eq!(
            apply_override(o, "pockets").unwrap().upper_levels,
            UpperLevels::Pockets
        );
        assert_eq!(
            apply_override(o, " relocate ").unwrap().upper_levels,
            UpperLevels::Relocate
        );
        assert!(apply_override(o, "both").is_err());
    }

    #[test]
    fn only_the_storeys_arrived_on_are_kept() {
        // Upper deck: content on storey 1 only (its entrance and door).
        assert_eq!(kept_storeys(2, &BTreeSet::from([1])), vec![1]);
        // A storey reached by a stair landing stays.
        assert_eq!(kept_storeys(3, &BTreeSet::from([0, 2])), vec![0, 2]);
        // Nothing known: everything is built.
        assert_eq!(kept_storeys(2, &BTreeSet::new()), vec![0, 1]);
    }

    #[test]
    fn the_region_hull_holds_its_points_and_grows_by_the_margin() {
        let pts = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [5.0, 5.0],
        ];
        let hull = region_hull(&pts, 1.0).unwrap();
        assert_eq!(hull.len(), 4, "the inner point is no corner");
        assert!(hull.iter().all(|q| q[0] < 0.0 || q[0] > 10.0));
        assert!(region_hull(&pts[..2], 1.0).is_none());
    }

    #[test]
    fn auto_exterior_is_a_vignette_for_a_cramped_town_and_full_for_decks() {
        use map_builder::hub::{HubDoor, HubLevel};
        let row = |l: u8, x0: f64, x1: f64| HubLevel {
            level: l,
            samples: (0..)
                .map(|i| x0 + 64.0 * f64::from(i))
                .take_while(|x| *x <= x1)
                .map(|x| [x, 0.0])
                .collect(),
            height: 100.0 * f32::from(l),
        };
        let gate = HubDoor {
            reference: "gate".into(),
            level: 0,
            position: [0.0; 3],
            target_cell: "world".into(),
            target_interior: false,
            partner: None,
        };
        // A crater town: walkways over a fifth of its ground, the gate below.
        let crater = HubInput {
            levels: vec![row(0, 0.0, 6400.0), row(1, 0.0, 1600.0)],
            exterior_cells: BTreeSet::from(["town".to_owned()]),
            doors: vec![gate.clone()],
            ..HubInput::default()
        };
        assert_eq!(choose_exterior(&crater, 64.0).0, ExteriorMode::Vignette);
        // One level: never cramped.
        let flat = HubInput {
            levels: vec![row(0, 0.0, 6400.0)],
            ..crater.clone()
        };
        assert_eq!(choose_exterior(&flat, 64.0).0, ExteriorMode::Full);
        // Flat decks with no door out: the full exterior.
        let ship = HubInput {
            levels: vec![row(0, 0.0, 1280.0), row(1, -640.0, 3200.0)],
            exterior_cells: BTreeSet::from(["town".to_owned()]),
            ..HubInput::default()
        };
        assert_eq!(choose_exterior(&ship, 64.0).0, ExteriorMode::Full);
        // Barely covered ground: full.
        let open = HubInput {
            levels: vec![row(0, 0.0, 6400.0), row(1, 0.0, 192.0)],
            ..crater
        };
        assert_eq!(choose_exterior(&open, 64.0).0, ExteriorMode::Full);
    }

    #[test]
    fn the_plaza_is_the_open_area_holding_the_targets_cut_to_its_radius() {
        use map_builder::hub::HubLevel;
        // Ground: two open stretches parted by a covered middle.
        let ground: Vec<[f64; 2]> = (0..120).map(|i| [64.0 * f64::from(i), 0.0]).collect();
        let deck: Vec<[f64; 2]> = (40..80).map(|i| [64.0 * f64::from(i), 0.0]).collect();
        let input = HubInput {
            levels: vec![
                HubLevel {
                    level: 0,
                    samples: ground,
                    height: 0.0,
                },
                HubLevel {
                    level: 1,
                    samples: deck,
                    height: 300.0,
                },
            ],
            ..HubInput::default()
        };
        // Targets in the far stretch.
        let targets = [[6000.0, 0.0], [6400.0, 0.0], [100.0, 0.0]];
        let plaza = choose_plaza(&input, 0, 64.0, &targets).expect("a plaza");
        assert_eq!(plaza.held, 2);
        assert!(plaza.samples.iter().all(|p| p[0] >= 80.0 * 64.0 - 1.0));
        assert!(
            plaza
                .samples
                .iter()
                .all(|p| (p[0] - plaza.centre[0]).hypot(p[1] - plaza.centre[1]) <= PLAZA_MAX_RADIUS)
        );
        // No open ground: no plaza.
        let covered = HubInput {
            levels: vec![input.levels[1].clone(), {
                let mut l = input.levels[1].clone();
                l.level = 2;
                l
            }],
            ..HubInput::default()
        };
        assert!(choose_plaza(&covered, 1, 64.0, &targets).is_none());
    }

    #[test]
    fn a_plaza_hole_is_filled_for_the_fade() {
        // A ring of plaza hexes around one hex: the hole is filled, the
        // world outside is not.
        let centre = 100 * 200 + 100;
        let ring: BTreeSet<i32> = map_builder::walk::neighbours(centre).collect();
        let filled = plaza_filled(&ring);
        assert!(filled[centre as usize]);
        assert!(!filled[0]);
        assert!(ring.iter().all(|h| filled[*h as usize]));
    }

    #[test]
    fn exterior_override_reads_its_words() {
        let o = HubOptions::default();
        assert_eq!(o.exterior, ExteriorMode::Auto);
        assert_eq!(
            apply_exterior_override(o, "vignette").unwrap().exterior,
            ExteriorMode::Vignette
        );
        assert_eq!(
            apply_exterior_override(o, "none").unwrap().exterior,
            ExteriorMode::None
        );
        assert!(apply_exterior_override(o, "plaza").is_err());
    }

    #[test]
    fn hub_options_read_and_default() {
        let o: HubOptions = toml::from_str("").unwrap();
        assert_eq!(o.below_deck, BelowDeck::Picture);
        assert_eq!(o.upper_levels, UpperLevels::Auto);
        let o: HubOptions = toml::from_str("upper_levels = \"pockets\"").unwrap();
        assert_eq!(o.upper_levels, UpperLevels::Pockets);
        let o: HubOptions = toml::from_str("below_deck = \"none\"").unwrap();
        assert_eq!(o.below_deck, BelowDeck::None);
        assert!(toml::from_str::<HubOptions>("below = 1").is_err());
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
