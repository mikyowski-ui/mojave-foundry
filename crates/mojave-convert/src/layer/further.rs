//! An interior of more than three storeys (contracts 14.56).
//!
//! A map has three elevations. The storeys [`super::world_storeys`] leaves
//! out are built too, on further maps of the same interior: up to three on
//! each, chosen by the same rule, joined to the first map and to each other
//! by the interior's own stairs. The first map keeps the storeys it always
//! had. This module decides what is built where ([`plan`], pure) and plans
//! the further maps, after every other map of the layer, so that no map
//! number moves ([`plan_queued`]).

use std::sync::Arc;

use super::*;
use crate::handdown::{self, Home, Surface};

/// What a reference is to the choice of the further storeys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum What {
    /// A person, a creature, an item or something a player uses: a storey
    /// that holds one is worth building.
    Content,
    /// A teleport door, with the navmesh floor it stands on.
    Door(usize),
    /// A marker or a trigger: it stands on one map only.
    Single,
    /// Anything else with a mesh that does: a lamp a script switches, a
    /// speaker. One that hangs too high over its floor for a map to draw
    /// it stays with the first map.
    Thing,
    /// Plain scenery: every map whose height band holds it draws it.
    Scenery,
}

/// One reference of the interior.
#[derive(Debug, Clone)]
pub(super) struct Placed {
    pub form: mir::FormKey,
    pub at: [f32; 2],
    /// Its height span.
    pub z: [f32; 2],
    pub what: What,
}

/// Whether something stands between a reference and an eye.
type Blocked<'a> = dyn Fn(&mir::FormKey, [f32; 3], [f32; 3]) -> bool + 'a;

/// What stands in the interior, for [`plan`].
pub(super) struct Contents<'a> {
    pub references: &'a [Placed],
    pub blocked: &'a Blocked<'a>,
    /// How high over its floor a thing may hang ([`What::Thing`]).
    pub hang: f32,
}

/// One further map.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FurtherMap {
    /// The storeys left out so far, then (from `own`) those built on other
    /// maps, which only cap this map's height cut.
    pub storeys: Vec<Storey>,
    pub own: usize,
    pub rule: WorldStoreys,
    /// The elevation and the point it is entered at: its first teleport
    /// door, else its first stair.
    pub entrance: Option<(usize, [f32; 3])>,
}

/// A place on the interior's maps: map number (0: the first) and elevation.
type Place = (usize, usize);

/// A stair with an end on a further map, or across a storey built nowhere.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FurtherStair {
    pub label: String,
    pub ends: [(Place, [f32; 3]); 2],
}

/// The further maps of one interior.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct FurtherStoreys {
    pub maps: Vec<FurtherMap>,
    /// The references standing on a storey of a further map, with its number
    /// (1 for the first further map).
    owner: BTreeMap<mir::FormKey, usize>,
    /// Those of them that are plain scenery.
    scenery: BTreeSet<mir::FormKey>,
    pub stairs: Vec<FurtherStair>,
    pub lines: Vec<String>,
}

impl FurtherStoreys {
    /// Whether a reference stands on another map than `number`.
    pub fn elsewhere(&self, number: usize, form: &mir::FormKey) -> bool {
        self.owner.get(form).copied().unwrap_or(0) != number
    }

    /// Whether map `number` leaves the reference off: it stands on another
    /// map and is no plain scenery.
    pub fn gone(&self, number: usize, form: &mir::FormKey) -> bool {
        self.elsewhere(number, form) && !self.scenery.contains(form)
    }
}

/// The stairs a connector's landings make between `places`: on each map as
/// its own planning pairs them (neighbouring elevations), and between two
/// maps where the next landing up or down stands on another one.
fn pairs(landings: &[(Place, [f32; 3])]) -> Vec<[(Place, [f32; 3]); 2]> {
    let mut out = Vec::new();
    let maps: BTreeSet<usize> = landings.iter().map(|((m, _), _)| *m).collect();
    for m in &maps {
        let mut own: Vec<_> = landings.iter().filter(|(p, _)| p.0 == *m).collect();
        own.sort_by_key(|(p, _)| p.1);
        own.dedup_by_key(|(p, _)| p.1);
        out.extend(own.windows(2).map(|w| [*w[0], *w[1]]));
    }
    if maps.len() > 1 {
        let mut up = landings.to_vec();
        up.sort_by(|a, b| a.1[2].total_cmp(&b.1[2]).then(a.0.cmp(&b.0)));
        up.dedup_by_key(|(p, _)| *p);
        out.extend(
            up.windows(2)
                .filter(|w| w[0].0.0 != w[1].0.0)
                .map(|w| [w[0], w[1]]),
        );
    }
    out
}

/// Decides the further maps of an interior whose first map keeps `rule`'s
/// storeys. `triangles` are the split's floors' own, `hex` the source units
/// of a hex, `limit` how many maps the layer has numbers for, `blocked` whether
/// something stands between a reference and an eye. `None`: the
/// first map holds every storey worth building.
///
/// A left-out storey is built when somebody can get to it (a stair from a
/// built floor, through others left out, or a teleport door of its own) and
/// it is ground to walk ([`LANDING_HEXES`]) or holds something.
pub(super) fn plan(
    split: &map_builder::storeys::StoreySplit,
    storeys: &[Storey],
    rule: &WorldStoreys,
    triangles: &[Vec<[[f32; 3]; 3]>],
    contents: &Contents,
    hex: f32,
    limit: usize,
) -> Option<FurtherStoreys> {
    let Contents {
        references,
        blocked,
        hang,
    } = contents;
    let floors = split.floors.len();
    let landing_area = LANDING_HEXES * hex * hex;
    let mut place: Vec<Option<Place>> = (0..floors)
        .map(|f| rule.elevation_of_floor(storeys, f).map(|e| (0, e)))
        .collect();
    if limit == 0 || rule.chosen.is_empty() || place.iter().all(Option::is_some) {
        return None;
    }
    // The floor each reference stands on. A built floor comes first: it
    // wins a tie.
    let mut order: Vec<usize> = (0..floors).collect();
    order.sort_by_key(|f| place[*f].is_none());
    let surfaces: Vec<Surface> = order
        .iter()
        .flat_map(|&f| {
            triangles
                .get(f)
                .into_iter()
                .flatten()
                .map(move |t| Surface {
                    corners: *t,
                    elevation: Some(f),
                })
        })
        .collect();
    let floor_of: Vec<Option<usize>> = references
        .iter()
        .map(|r| match r.what {
            What::Door(f) => Some(f),
            what => {
                let hidden = |a, b| what != What::Content || blocked(&r.form, a, b);
                match handdown::home_in_sight(&surfaces, r.at, r.z, hidden) {
                    Home::On { floor_z, .. } if what == What::Thing && r.z[0] - floor_z > *hang => {
                        None
                    }
                    Home::On { elevation, .. } => Some(elevation),
                    _ => None,
                }
            }
        })
        .collect();
    let mut holds = vec![false; floors];
    let mut doors: BTreeSet<usize> = BTreeSet::new();
    for (r, f) in references.iter().zip(&floor_of) {
        let Some(f) = *f else { continue };
        match r.what {
            What::Content => holds[f] = true,
            What::Door(_) => {
                holds[f] = true;
                doors.insert(f);
            }
            What::Single | What::Thing | What::Scenery => {}
        }
    }
    // The floors somebody can get to.
    let mut reached: Vec<bool> = (0..floors)
        .map(|f| place[f].is_some() || doors.contains(&f))
        .collect();
    loop {
        let mut grew = false;
        for c in &split.connectors {
            if c.landings.iter().any(|l| reached[l.floor]) {
                for l in &c.landings {
                    grew |= !std::mem::replace(&mut reached[l.floor], true);
                }
            }
        }
        if !grew {
            break;
        }
    }
    let worth = |s: &Storey| {
        s.floors
            .iter()
            .any(|&f| reached[f] && (holds[f] || split.floors[f].area >= landing_area))
    };
    // The storeys left out, without the floors built already.
    let left = |place: &[Option<Place>]| -> Vec<Storey> {
        storeys
            .iter()
            .filter_map(|s| {
                storey_over(
                    split,
                    s.floors.iter().copied().filter(|f| place[*f].is_none()),
                )
            })
            .collect()
    };
    let mut out = FurtherStoreys::default();
    while out.maps.len() < limit {
        let mut lines = Vec::new();
        let mut here = left(&place);
        // What is left of a storey may be a landing: the first map's rule.
        join_landings(split, &mut here, landing_area, &mut lines);
        here.retain(|s| worth(s));
        if here.is_empty() {
            break;
        }
        let number = out.maps.len() + 1;
        let with_door: BTreeSet<usize> = here
            .iter()
            .enumerate()
            .filter(|(_, s)| s.floors.iter().any(|f| doors.contains(f)))
            .map(|(n, _)| n)
            .collect();
        let (chosen, merged) = choose_storeys(split, &here, &with_door, &doors, hex, &mut lines);
        join_rests(split, &mut here, &chosen, &merged, landing_area, &mut lines);
        let mut own = WorldStoreys {
            chosen,
            merged,
            ..WorldStoreys::default()
        };
        let mut placed = Vec::new();
        for s in &here {
            for &f in &s.floors {
                if let Some(e) = own.elevation_of_floor(&here, f) {
                    placed.push((f, e));
                }
            }
        }
        for (r, f) in references.iter().zip(&floor_of) {
            if let (What::Door(_), Some(f)) = (r.what, f)
                && let Some(s) = storey_of(&here, *f)
            {
                let form = r.form.to_string();
                own.door_storeys.insert(form.clone(), s);
                own.door_floors.insert(form.clone(), *f);
                if let Some(e) = own.elevation_of_floor(&here, *f) {
                    own.door_elevations.insert(form, e);
                }
            }
        }
        // The storeys of the other maps, for the height cut.
        let mut elsewhere: BTreeMap<Place, Vec<usize>> = BTreeMap::new();
        for (f, p) in place.iter().enumerate() {
            if let Some(p) = p {
                elsewhere.entry(*p).or_default().push(f);
            }
        }
        for (f, e) in placed {
            place[f] = Some((number, e));
        }
        own.lines = lines;
        let count = here.len();
        here.extend(
            elsewhere
                .into_values()
                .filter_map(|floors| storey_over(split, floors.into_iter())),
        );
        out.maps.push(FurtherMap {
            storeys: here,
            own: count,
            rule: own,
            entrance: None,
        });
    }
    if out.maps.is_empty() {
        return None;
    }
    for (r, f) in references.iter().zip(&floor_of) {
        if let Some((number @ 1.., _)) = f.and_then(|f| place[f]) {
            out.owner.insert(r.form.clone(), number);
            if r.what == What::Scenery {
                out.scenery.insert(r.form.clone());
            }
        }
    }
    // The stairs: the first map plans its own between its elevations, each
    // further map too; here those between two maps, then those across
    // storeys built nowhere.
    let places: Vec<Place> = place
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let node = |p: Place| places.iter().position(|q| *q == p).unwrap_or(0);
    let mut direct: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for c in &split.connectors {
        let landings: Vec<(Place, [f32; 3])> = c
            .landings
            .iter()
            .filter_map(|l| Some((place[l.floor]?, l.point)))
            .collect();
        for [a, b] in pairs(&landings) {
            let key = (node(a.0).min(node(b.0)), node(a.0).max(node(b.0)));
            let n = direct.entry(key).or_default();
            *n += 1;
            if a.0.0 != b.0.0 {
                out.stairs.push(FurtherStair {
                    label: format!(
                        "stairs {}:{}-{}:{}{}",
                        a.0.0,
                        a.0.1,
                        b.0.0,
                        b.0.1,
                        if *n > 1 {
                            format!(" #{n}")
                        } else {
                            String::new()
                        }
                    ),
                    ends: [a, b],
                });
            }
        }
    }
    let mut nodes: Vec<Storey> = places
        .iter()
        .filter_map(|p| storey_over(split, (0..floors).filter(|f| place[*f] == Some(*p))))
        .collect();
    let chosen: Vec<usize> = (0..nodes.len()).collect();
    nodes.extend(left(&place));
    let mut doors_on: Vec<Vec<[f32; 3]>> = vec![Vec::new(); places.len()];
    for (r, f) in references.iter().zip(&floor_of) {
        if let (What::Door(_), Some(p)) = (r.what, f.and_then(|f| place[f])) {
            doors_on[node(p)].push([r.at[0], r.at[1], r.z[0]]);
        }
    }
    for (a, b, label) in bridge_storeys(split, &nodes, &chosen, &direct, &doors_on) {
        let (pa, pb) = (places[a.0], places[b.0]);
        out.lines.push(format!(
            "stair across left-out storeys: map {} elevation {} to map {} elevation {} ({label})",
            pa.0, pa.1, pb.0, pb.1
        ));
        out.stairs.push(FurtherStair {
            label: format!("stairs {}:{}-{}:{} across", pa.0, pa.1, pb.0, pb.1),
            ends: [(pa, a.1), (pb, b.1)],
        });
    }
    for (n, map) in out.maps.iter_mut().enumerate() {
        let number = n + 1;
        map.entrance = references
            .iter()
            .filter(|r| matches!(r.what, What::Door(_)))
            .find_map(|r| {
                let e = map.rule.door_elevations.get(&r.form.to_string())?;
                Some((*e, [r.at[0], r.at[1], r.z[0]]))
            })
            .or_else(|| {
                out.stairs
                    .iter()
                    .flat_map(|s| &s.ends)
                    .find(|((m, _), _)| *m == number)
                    .map(|((_, e), p)| (*e, *p))
            });
        let storeys: Vec<String> = map
            .rule
            .chosen
            .iter()
            .map(|s| format!("z {:.1}", map.storeys[*s].floor_z))
            .collect();
        out.lines.push(format!(
            "further map {number}: storeys {} ({} floors merged onto them), {} references stand there",
            storeys.join(", "),
            map.rule.merged.len(),
            out.owner.values().filter(|m| **m == number).count()
        ));
    }
    Some(out)
}

/// The storey of these floors; `None` with none.
fn storey_over(
    split: &map_builder::storeys::StoreySplit,
    floors: impl Iterator<Item = usize>,
) -> Option<Storey> {
    let floors: Vec<usize> = floors.collect();
    let largest = floors.iter().copied().max_by(|a, b| {
        split.floors[*a]
            .area
            .total_cmp(&split.floors[*b].area)
            .then(b.cmp(a))
    })?;
    Some(Storey {
        floor_z: split.floors[largest].floor_z,
        area: floors.iter().map(|f| split.floors[*f].area).sum(),
        floors,
    })
}

/// Base kinds drawn as plain scenery.
const SCENERY_KINDS: [&str; 6] = ["STAT", "SCOL", "MSTT", "TREE", "GRAS", "LIGH"];

/// [`plan`] for a scene: its references with what they are, the doors'
/// floors from the storey rule.
pub(super) fn of_scene(
    mir: &Mir,
    scene: &map::Scene,
    split: &map_builder::storeys::StoreySplit,
    storeys: &[Storey],
    rule: &WorldStoreys,
    limit: usize,
) -> Result<Option<FurtherStoreys>, ConvertError> {
    // A turned room's window is placed about its centre: not handled.
    if !scene.yaw.is_identity()
        || (0..split.floors.len()).all(|f| rule.elevation_of_floor(storeys, f).is_some())
    {
        return Ok(None);
    }
    let mut corners: BTreeMap<(String, u32), [[f32; 3]; 3]> = BTreeMap::new();
    for navmesh in scene.cells.iter().flat_map(|c| &c.navmeshes) {
        let form = navmesh.form.to_string();
        for i in 0..navmesh.triangles.len() {
            if let Some(c) = navmesh.corners(i) {
                corners.insert((form.clone(), i as u32), c);
            }
        }
    }
    let triangles: Vec<Vec<[[f32; 3]; 3]>> = split
        .floors
        .iter()
        .map(|f| {
            f.members
                .iter()
                .filter_map(|m| corners.get(m).copied())
                .collect()
        })
        .collect();
    let all: Vec<mir::Reference> = scene
        .cells
        .iter()
        .flat_map(|c| c.references.iter().cloned())
        .collect();
    let named = handdown_named(mir)?;
    let single = exclusive_of(mir, &all);
    let mut facts = BaseFacts::new(mir)?;
    let mut references = Vec::new();
    for r in &all {
        if r.flags.deleted || !r.transform.is_finite() {
            continue;
        }
        let key = r.form.to_string();
        let kind = r.base_kind.as_deref().unwrap_or("");
        let [x, y, z] = r.transform.position;
        let item = scene.slicer_config.item_kinds.iter().any(|k| k == kind);
        let mut span = [z, z];
        let what = if r.teleport.is_some() {
            match rule.door_floors.get(&key) {
                Some(f) => What::Door(*f),
                None => continue,
            }
        } else if matches!(kind, "NPC_" | "CREA") {
            span[1] += handdown::EYES;
            What::Content
        } else if SCENERY_KINDS.contains(&kind) && !single.contains(&key) {
            What::Scenery
        } else {
            if let Some(b) = sliced_bounds_z(mir, &scene.slicer_config, r) {
                span = b;
            } else if let Some(b) = crate::placements::trigger_bounds(r) {
                let half = if b.shape == "sphere" {
                    b.half[0]
                } else {
                    b.half[2]
                };
                let half = (half * r.transform.scale).abs();
                span = [z - half, z + half];
            }
            if item || handdown::missed(kind, item, facts.of(r, &named)) {
                What::Content
            } else if r.mesh.is_some() {
                What::Thing
            } else {
                What::Single
            }
        };
        references.push(Placed {
            form: r.form.clone(),
            at: [x, y],
            z: span,
            what,
        });
    }
    let sight = Sight::new(mir, &scene.slicer_config, all.iter());
    let cut = scene.slicer_config.interior.as_ref();
    Ok(plan(
        split,
        storeys,
        rule,
        &triangles,
        &Contents {
            references: &references,
            blocked: &|own, a, b| sight.blocked(own, a, b),
            hang: cut.map_or(f32::INFINITY, |c| c.hang_clearance),
        },
        scene.window.size / 200.0,
        limit,
    ))
}

/// An interior whose further maps wait for the layer's other maps.
pub(super) struct Queued {
    pub inputs: Inputs,
    pub layout: Arc<InteriorLayout>,
    pub further: Arc<FurtherStoreys>,
    /// The first map's stem, and with a split one its districts'.
    pub first: Vec<String>,
    pub districts: Option<Arc<map_builder::districts::DistrictSplit>>,
}

/// What makes a map one of several of an interior's storeys.
#[derive(Debug, Clone, Default)]
pub(crate) struct ShareOf {
    /// 0: the first map (or a district of it).
    pub number: usize,
    /// The first map's stem (a further map's).
    pub first: String,
    /// The scenery it draws that stands on another of the maps: listed
    /// there.
    pub elsewhere: BTreeSet<String>,
}

/// The stem of further map `number` of the map `first`: its first four and
/// last two characters and `u2`, `u3`, so that a build of some areas names
/// it as the whole world does.
fn stem_of(first: &str, number: usize, taken: &BTreeSet<String>) -> String {
    let body = if first.is_ascii() && first.len() > 6 {
        format!("{}{}", &first[..4], &first[first.len() - 2..])
    } else {
        first.to_owned()
    };
    let own = format!("{body}u{}", number + 1);
    if number < 9 && own.len() <= 8 && !taken.contains(&own) {
        own
    } else {
        auto_stem(first, "", taken)
    }
}

/// The window of a further map: its floors' ground and its doors centred in
/// the engine's view border, at a spacing that holds them.
fn window_of(
    queued: &Queued,
    map: &FurtherMap,
) -> Result<Option<(Inputs, MapWindow, String)>, ConvertError> {
    let layout = &queued.layout;
    let Some(split) = &layout.split else {
        return Ok(None);
    };
    let mut points: Vec<[f64; 2]> = Vec::new();
    for (f, floor) in split.floors.iter().enumerate() {
        if map.rule.elevation_of_floor(&map.storeys, f).is_some() {
            for x in [floor.min[0], floor.max[0]] {
                for y in [floor.min[1], floor.max[1]] {
                    points.push([f64::from(x), f64::from(y)]);
                }
            }
        }
    }
    for r in &layout.all_references {
        if map.rule.door_elevations.contains_key(&r.form.to_string()) {
            let [x, y, _] = r.transform.position;
            points.push([f64::from(x), f64::from(y)]);
        }
    }
    let Some(first) = points.first().copied() else {
        return Ok(None);
    };
    let mut centre = [first[0] as f32, first[1] as f32];
    // The first map may stand at a wider spacing: not this one's.
    let mut units = 0.0f64;
    let mut needed = 0.0f64;
    for _ in 0..2 {
        let mut one = queued.inputs.clone();
        if let Some(r) = &mut one.slice.readability {
            r.units_per_hex = None;
        }
        if units > 0.0 {
            one = inputs_at(&one, units);
        }
        let r = one.readability()?;
        units = r.units_per_hex;
        let projection = Projection::new(&r.map_calibration(&one.calibration)).map_err(stage)?;
        let window = MapWindow::from_center(centre, projection.tile_units());
        let Some(fit) =
            crate::view_fit::fit(&window, &projection, &points, first, r.world_yaw_deg, units)
        else {
            return Ok(None);
        };
        centre = fit.centre_after;
        needed = fit.smallest_units_per_hex;
        units = needed.ceil().clamp(units, 280.0);
    }
    let mut one = inputs_at(&queued.inputs, units);
    one.slice.map_center = Some(centre);
    one.slice.entrance = None;
    one.slice.districts = None;
    one.slice.split = None;
    one.slice.district_margin_hexes = None;
    one.slice.town_exit = None;
    let r = one.readability()?;
    let projection = Projection::new(&r.map_calibration(&one.calibration)).map_err(stage)?;
    let window = MapWindow::from_center(centre, projection.tile_units());
    let line = format!(
        "window centred at ({:.0}, {:.0}), units_per_hex {units:.0} (needed {needed:.1})",
        centre[0], centre[1]
    );
    Ok(Some((one, window, line)))
}

/// Plans the queued further maps behind every other map of the layer.
pub(super) fn plan_queued(mir: &Mir, plan: &mut Plan) -> Result<(), ConvertError> {
    for queued in std::mem::take(&mut plan.further) {
        let at = |plan: &Plan, stem: &str| plan.maps.iter().position(|m| m.stem == stem);
        let first: Vec<Option<usize>> = queued.first.iter().map(|s| at(plan, s)).collect();
        let mut index = vec![usize::MAX];
        for (k, map) in queued.further.maps.iter().enumerate() {
            let number = k + 1;
            let stem = stem_of(&queued.first[0], number, &plan.taken_stems);
            let Some((mut inputs, window, line)) = window_of(&queued, map)? else {
                index.push(usize::MAX);
                continue;
            };
            inputs.slice.map = Some(stem.clone());
            plan.taken_stems.insert(stem);
            let m = plan.maps.len();
            let mut stairs = Vec::new();
            let (mut run, _) = plan_interior_with(
                &inputs,
                mir,
                m,
                &mut stairs,
                plan,
                Some(&InteriorDistrictInput {
                    window,
                    layout: InteriorDistrictLayout::Further {
                        layout: &queued.layout,
                        further: &queued.further,
                        number,
                    },
                }),
            )?;
            run.split_lines.insert(
                0,
                format!(
                    "further map {number} of the interior of `{}` (contracts 14.56): {line}",
                    queued.first[0]
                ),
            );
            if let Some(share) = &mut run.share {
                share.first.clone_from(&queued.first[0]);
            }
            plan.maps.push(run);
            plan.stairs.extend(stairs);
            index.push(m);
        }
        let mut lost = Vec::new();
        for stair in &queued.further.stairs {
            let end = |((number, e), point): &(Place, [f32; 3])| {
                let map = match number {
                    0 => match &queued.districts {
                        Some(d) => {
                            let k = d.owner_of([f64::from(point[0]), f64::from(point[1])])?;
                            (*first.get(k)?)?
                        }
                        None => (*first.first()?)?,
                    },
                    n => index.get(*n).copied().filter(|m| *m != usize::MAX)?,
                };
                Some(map_builder::Landing {
                    map,
                    elevation: *e as u8,
                    point: *point,
                })
            };
            match (end(&stair.ends[0]), end(&stair.ends[1])) {
                (Some(a), Some(b)) => plan.stairs.push(map_builder::StairLink {
                    label: format!("{} {}", queued.first[0], stair.label),
                    ends: [a, b],
                }),
                _ => lost.push(format!("{}: a landing is on no map", stair.label)),
            }
        }
        if let Some(m) = first.first().copied().flatten() {
            plan.maps[m].split_lines.extend(lost);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: f32 = 70.0;

    fn key(n: u32) -> mir::FormKey {
        mir::FormKey::new("test.esm", n)
    }

    /// Storeys over each other, 256 units apart from z 0, each a square of
    /// `hexes` hexes, and the connectors between them.
    fn house(
        hexes: &[f32],
        joins: &[(usize, usize)],
    ) -> (map_builder::storeys::StoreySplit, Vec<Vec<[[f32; 3]; 3]>>) {
        let z = |n: usize| 256.0 * n as f32;
        let landing = |n: usize| map_builder::storeys::StoreyLanding {
            floor: n,
            point: [10.0, 10.0, z(n)],
        };
        let mut floors = Vec::new();
        let mut triangles = Vec::new();
        for (n, hexes) in hexes.iter().enumerate() {
            let side = (hexes * HEX * HEX).sqrt();
            floors.push(map_builder::storeys::Floor {
                floor_z: z(n),
                z_range: [z(n); 2],
                area: side * side,
                triangles: 2,
                min: [0.0; 2],
                max: [side; 2],
                centre: [side / 2.0; 2],
                members: Vec::new(),
            });
            let c = |x: f32, y: f32| [x * side, y * side, z(n)];
            triangles.push(vec![
                [c(0.0, 0.0), c(1.0, 0.0), c(1.0, 1.0)],
                [c(0.0, 0.0), c(1.0, 1.0), c(0.0, 1.0)],
            ]);
        }
        let split = map_builder::storeys::StoreySplit {
            floors,
            connectors: joins
                .iter()
                .map(|&(a, b)| map_builder::storeys::Connector {
                    triangles: 2,
                    z_range: [z(a), z(b)],
                    landings: vec![landing(a), landing(b)],
                })
                .collect(),
            triangles: 0,
            floor_triangles: 0,
            connector_triangles: 0,
            neighbours: true,
        };
        (split, triangles)
    }

    fn unseen(references: &[Placed]) -> Contents<'_> {
        Contents {
            references,
            blocked: &|_, _, _| true,
            hang: 128.0,
        }
    }

    fn at(n: u32, z: f32, what: What) -> Placed {
        Placed {
            form: key(n),
            at: [200.0, 200.0],
            z: [z, z],
            what,
        }
    }

    fn decide(
        hexes: &[f32],
        joins: &[(usize, usize)],
        references: &[Placed],
        limit: usize,
    ) -> (WorldStoreys, Option<FurtherStoreys>) {
        let (split, triangles) = house(hexes, joins);
        let mut storeys = group_floors(&split, &map_builder::storeys::SplitOptions::default());
        let doors: Vec<(String, [f32; 3])> = references
            .iter()
            .filter(|r| matches!(r.what, What::Door(_)))
            .map(|r| (r.form.to_string(), [r.at[0], r.at[1], r.z[0]]))
            .collect();
        let rule = world_storeys(&split, &mut storeys, &doors, HEX * 200.0);
        let further = plan(
            &split,
            &storeys,
            &rule,
            &triangles,
            &unseen(references),
            HEX,
            limit,
        );
        (rule, further)
    }

    const CHAIN: [(usize, usize); 7] = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7)];

    #[test]
    fn a_storey_left_out_stands_on_a_map_of_its_own() {
        // Four storeys on one stair; the second is the smallest.
        let references = [
            at(1, 0.0, What::Door(0)),
            at(2, 256.0, What::Content),
            at(3, 256.0, What::Scenery),
            at(4, 512.0, What::Content),
            at(5, 256.0, What::Single),
            at(6, 266.0, What::Thing),
            at(7, 456.0, What::Thing),
        ];
        let hexes = [900.0, 300.0, 900.0, 900.0];
        let (rule, further) = decide(&hexes, &CHAIN[..3], &references, 9);
        assert_eq!(rule.chosen, [0, 2, 3], "the first map keeps its choice");
        let further = further.expect("a further map");
        let [map] = further.maps.as_slice() else {
            panic!("{further:?}");
        };
        assert_eq!(map.rule.chosen, [0]);
        assert_eq!(map.storeys[0].floor_z, 256.0);
        assert_eq!((map.own, map.storeys.len()), (1, 4));
        // The person and the marker are there and nowhere else; scenery is
        // drawn on both, and listed there.
        for n in [2, 5, 6] {
            assert!(further.gone(0, &key(n)) && !further.gone(1, &key(n)));
        }
        assert!(further.elsewhere(0, &key(3)) && !further.gone(0, &key(3)));
        // A speaker under its ceiling stays where it was drawn.
        for n in [1, 4, 7] {
            assert!(!further.gone(0, &key(n)) && further.gone(1, &key(n)));
        }
        // Its stairs, one down and one up, and none across it.
        let ends: Vec<(Place, Place)> = further
            .stairs
            .iter()
            .map(|s| (s.ends[0].0, s.ends[1].0))
            .collect();
        assert_eq!(ends, [((0, 0), (1, 0)), ((1, 0), (0, 1))]);
        // No door: entered by its first stair.
        assert_eq!(map.entrance, Some((0, [10.0, 10.0, 256.0])));
    }

    #[test]
    fn many_storeys_take_several_maps() {
        let references = [at(1, 0.0, What::Door(0)), at(2, 1792.0, What::Door(7))];
        let hexes = [900.0, 100.0, 200.0, 900.0, 300.0, 400.0, 500.0, 900.0];
        let (rule, further) = decide(&hexes, &CHAIN, &references, 9);
        assert_eq!(rule.chosen, [0, 3, 7]);
        let further = further.unwrap();
        let floors: Vec<Vec<f32>> = further
            .maps
            .iter()
            .map(|m| {
                m.rule
                    .chosen
                    .iter()
                    .map(|s| m.storeys[*s].floor_z)
                    .collect()
            })
            .collect();
        assert_eq!(floors, [vec![1024.0, 1280.0, 1536.0], vec![256.0, 512.0]]);
        // Every storey is reached from the first map's.
        let mut seen: BTreeSet<Place> = [(0, 0)].into();
        let mut stairs: Vec<(Place, Place)> = further
            .stairs
            .iter()
            .map(|s| (s.ends[0].0, s.ends[1].0))
            .collect();
        stairs.extend([((1, 0), (1, 1)), ((1, 1), (1, 2)), ((2, 0), (2, 1))]);
        for _ in 0..8 {
            for (a, b) in &stairs {
                if seen.contains(a) || seen.contains(b) {
                    seen.extend([*a, *b]);
                }
            }
        }
        assert_eq!(seen.len(), 8, "{stairs:?}");
        // With one number left the rest stays out, and a stair crosses it.
        let (_, one) = decide(&hexes, &CHAIN, &references, 1);
        let one = one.unwrap();
        assert_eq!(one.maps.len(), 1);
        assert!(one.stairs.iter().any(|s| s.label.ends_with("across")));
        assert!(decide(&hexes, &CHAIN, &references, 0).1.is_none());
    }

    #[test]
    fn a_storey_nobody_gets_to_or_without_ground_is_not_built() {
        let door = at(1, 0.0, What::Door(0));
        let held = at(2, 256.0, What::Content);
        let hexes = [900.0, 300.0, 900.0, 900.0];
        // No stair to it.
        let refs = [door.clone(), held.clone()];
        assert!(decide(&hexes, &[(0, 2), (2, 3)], &refs, 9).1.is_none());
        // A door of its own: three hold none, so it is on the first map.
        let own = [door.clone(), at(2, 256.0, What::Door(1))];
        assert_eq!(decide(&hexes, &[], &own, 9).0.chosen, [0, 1, 2]);
        // A scrap of ground, too large to be a landing's: with something on
        // it, and without. (Two landings under the limit join a storey.)
        let (split, triangles) = house(&[900.0, 10.0, 900.0, 900.0], &CHAIN[..3]);
        let storeys = group_floors(&split, &map_builder::storeys::SplitOptions::default());
        let rule = WorldStoreys {
            chosen: vec![0, 2, 3],
            ..WorldStoreys::default()
        };
        let small =
            |refs: &[Placed]| plan(&split, &storeys, &rule, &triangles, &unseen(refs), HEX, 9);
        assert!(small(std::slice::from_ref(&door)).is_none());
        assert!(small(&[door, held]).is_some());
    }

    #[test]
    fn what_is_left_of_a_merged_storey_is_a_landing_of_the_floor_it_leads_to() {
        // Three storeys over each other, and a fourth of three floors: a hall
        // clear of all of them, which is merged, and a dip and a ledge under
        // the others' plan, each with something in it.
        let setup = |dip: f32, joins: &[(usize, usize)]| {
            let (mut split, triangles) = house(&[900.0, 900.0, 900.0, 400.0, dip, 2.0], joins);
            for f in [3, 4, 5] {
                split.floors[f].floor_z = 768.0 + f as f32;
                split.floors[f].z_range = [768.0 + f as f32; 2];
            }
            split.floors[3].min[0] += 9000.0;
            split.floors[3].max[0] += 9000.0;
            let mut storeys = group_floors(&split, &map_builder::storeys::SplitOptions::default());
            assert_eq!(storeys.len(), 4);
            let doors = [("door".to_owned(), [100.0, 100.0, 0.0])];
            let rule = world_storeys(&split, &mut storeys, &doors, HEX * 200.0);
            assert!(rule.merged.iter().any(|m| m.floor == 3), "{:?}", rule.lines);
            (split, triangles, storeys, rule)
        };
        let joins = [(0, 1), (1, 2), (2, 3), (4, 0), (4, 1), (5, 1)];
        let (split, triangles, storeys, rule) = setup(1.0, &joins);
        for (floor, elevation) in [(4, 0), (5, 1)] {
            assert_eq!(rule.elevation_of_floor(&storeys, floor), Some(elevation));
        }
        assert!(rule.lines.iter().any(|l| l.starts_with("landing joined")));
        let held = [at(2, 772.0, What::Content)];
        let further = |split: &_, triangles: &[_], storeys: &[_], rule: &_| {
            plan(split, storeys, rule, triangles, &unseen(&held), HEX, 9)
        };
        assert!(further(&split, &triangles, &storeys, &rule).is_none());
        // Ground of its own, or no stair to a kept floor: as before.
        let (split, triangles, storeys, rule) = setup(100.0, &joins);
        assert_eq!(rule.elevation_of_floor(&storeys, 4), None);
        assert!(further(&split, &triangles, &storeys, &rule).is_some());
        let (_, _, storeys, rule) = setup(1.0, &joins[..3]);
        assert_eq!(rule.elevation_of_floor(&storeys, 4), None);
    }

    #[test]
    fn a_landing_left_out_joins_the_further_storey_it_leads_to() {
        // Five storeys; what the first map leaves is one of 300 hexes and the
        // stair head over it.
        let (split, triangles) = house(&[900.0, 900.0, 900.0, 300.0, 5.0], &CHAIN[..4]);
        let storeys = group_floors(&split, &map_builder::storeys::SplitOptions::default());
        let rule = WorldStoreys {
            chosen: vec![0, 1, 2],
            ..WorldStoreys::default()
        };
        let held = [at(1, 768.0, What::Content), at(2, 1024.0, What::Content)];
        let further = plan(&split, &storeys, &rule, &triangles, &unseen(&held), HEX, 9).unwrap();
        let [map] = further.maps.as_slice() else {
            panic!("{further:?}");
        };
        assert_eq!(map.rule.chosen, [0]);
        assert_eq!(map.storeys[0].floors, [3, 4]);
        assert!(!further.gone(1, &key(2)));
        assert_eq!(further.stairs.len(), 1, "{:?}", further.stairs);
    }

    #[test]
    fn a_further_map_has_a_stem_of_its_own() {
        let mut taken: BTreeSet<String> = ["hoover08".to_owned()].into();
        assert_eq!(stem_of("hoover08", 1, &taken), "hoov08u2");
        assert_eq!(stem_of("lab", 2, &taken), "labu3");
        taken.insert("hoov08u2".to_owned());
        assert_eq!(stem_of("hoover08", 1, &taken), "hoover02");
    }
}
