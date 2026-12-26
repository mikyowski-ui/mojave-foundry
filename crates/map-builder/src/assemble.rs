//! [`build_layer`]: from the input to a checked mod layer, and [`build`],
//! the single-map adapter behind [`crate::build_map`].
//!
//! The order (`DESIGN-levels.md` (2)): validate every input; plan every
//! map (phase A, `plan`); resolve stub exits, door links and stairs between
//! the plans (phase B, `links`); join islands, choose entrances, place
//! critters (phase C); check the layer's budgets; write through the
//! [`LayerBuilder`]; register the maps and ship the tables; verify.

use std::collections::{BTreeMap, BTreeSet};

use emit::map::{CritterPlacement as CritterRecord, MAP_NAME_BYTES, empty_map, plain_object};
use emit::proto::{self, DoorSpec, ItemStats, Material, ObjectFlags, ProtoCommon};
use emit::{
    CRITTER_LIST_PATH, CritterList, CritterSpec, FID_INDEX_CAP, ProtoList, WeaponCode,
    critter_object, critter_prototype,
};
use vault_formats::map::{MAX_OBJECTS, MapObject, ObjectDetail, ObjectState, TilePair};
use vault_formats::pro::{BasicFlags, Category, LockFlags};
use vault_formats::{Fid, Prototype};

use crate::budget::{ART_CRITTERS, ART_MISC, ART_SCENERY, ART_TILES, ART_WALLS, BUILD_LISTS};
use crate::critters::{self, AI_TXT};
use crate::exits::{DoorExit, STUB_ENTRY, STUB_EXIT_RADIUS, STUB_FLOOR_RADIUS};
use crate::furniture::FurnitureReport;
use crate::islands;
use crate::layer::{BLANK_TILE, LayerBuilder, art_category, art_key, base_error, directory};
use crate::loot::MapLoot;
use crate::loot_build::Loot;
use crate::names::{map_stem, message_text, stub_stem};
use crate::plan::{self, CellIndex, CritterLevel, DoorMode, effective_blocking};
use crate::walk::{Frame, HEXES};
use crate::{
    ArtListReport, BLANK_SQUARE, BuildError, BuildInput, BuildReport, Built, BuiltLayer, BuiltMap,
    ComponentReport, CritterComponent, CritterPrototypeReport, CritterSetReport, ElevationInput,
    ElevationReport, ExitComponents, ExitReport, HiddenCritter, InteriorReport, LayerInput,
    LayerOptions, LinkReport, MapInput, ObjectRef, PlacedCritter, Role,
};

/// Records the top-level objects a placement just became (`objects[first..]`)
/// in the exact reference-to-object map, and for a hidden placement sets
/// the hidden flag on each and lists it.
#[allow(clippy::too_many_arguments)]
fn note_objects(
    objects: &mut [MapObject],
    first: usize,
    placement: &crate::Placement,
    level: u8,
    hidden: bool,
    listed: bool,
    refs: &mut Vec<ObjectRef>,
    hidden_objects: &mut Vec<(String, u8, i32)>,
) {
    for object in &mut objects[first..] {
        if hidden {
            object.flags = BasicFlags(object.flags.0 | BasicFlags::HIDDEN.0);
        }
        let hex = object.hex.unwrap_or(placement.hex);
        // Another district's scenery drawn as context is no object of
        // this map's references.
        if !listed {
            continue;
        }
        refs.push(ObjectRef {
            reference: placement.reference.clone(),
            elevation: level,
            id: object.id,
            hex,
            pid: object.pid,
            hidden,
            closes: None,
        });
        if hidden {
            hidden_objects.push((placement.reference.clone(), level, hex));
        }
    }
}

/// The exit-grid prototype every exit uses (variant 0).
pub(crate) const EXIT_GRID_PID: u32 = 0x0500_0010;
pub(crate) use crate::layer::MAPS_TXT;

fn role_category(role: Role) -> Category {
    match role {
        Role::WallStrip => Category::Wall,
        Role::Scenery | Role::Door | Role::FloorPiece => Category::Scenery,
        Role::Container | Role::Item => Category::Item,
    }
}

/// Whether a placement is scenery the hand uses: named so by the caller
/// ([`crate::Interaction::usable`]), or a thing that opens a way.
fn usable(plan: &plan::MapPlan, e: usize, placement: &crate::Placement) -> bool {
    let named = plan.input.options.interaction.as_ref();
    let opens = plan.elevations[e].closed_ways.iter();
    placement.role == Role::Scenery
        && (named.is_some_and(|i| i.usable.contains(&placement.reference))
            || opens
                .filter(|way| way.opens && !way.played)
                .any(|way| way.reference == placement.reference))
}

pub(crate) fn object_flags(role: Role, blocking: bool) -> ObjectFlags {
    match role {
        Role::FloorPiece => ObjectFlags::FLOOR,
        Role::Item => ObjectFlags {
            blocking: false,
            light_through: true,
            shoot_through: true,
            flat: true,
            no_highlight: false,
            never_cut: false,
        },
        _ if blocking => ObjectFlags::SOLID,
        _ => ObjectFlags {
            blocking: false,
            light_through: true,
            shoot_through: true,
            flat: false,
            no_highlight: false,
            never_cut: false,
        },
    }
}

/// The blocker: stops movement, lets light and shots through, and cannot
/// be highlighted.
const BLOCKER_FLAGS: ObjectFlags = ObjectFlags {
    blocking: true,
    light_through: true,
    shoot_through: true,
    flat: false,
    no_highlight: true,
    never_cut: false,
};

fn material(role: Role) -> Material {
    match role {
        Role::Door | Role::Container => Material::Wood,
        _ => Material::Stone,
    }
}

/// The part of a placement's prototype key beyond its art, role and
/// blocking: the catalogue's label, else (with clean descriptions) its
/// display name.
fn proto_extra(
    options: &crate::BuildOptions,
    placement: &crate::Placement,
    extra: Option<&crate::loot_build::Extra>,
) -> Option<String> {
    match extra {
        Some(x) => Some(x.label.clone()),
        None if options.clean_descriptions => options
            .display_names
            .get(&placement.reference)
            .map(|name| format!("\u{1}name {name}")),
        None => None,
    }
}

/// How many doors of its picture stand on a hidden door's hex before it: a
/// script finds an object by hex and PID, so two that take turns there need
/// a PID each. 0 for everything else.
fn like_doors(elevation: &crate::plan::ElevationPlan, placement: &crate::Placement) -> usize {
    if placement.role != Role::Door {
        return 0;
    }
    let hidden = &elevation.hidden_placements;
    let Some(own) = hidden
        .iter()
        .position(|p| p.reference == placement.reference && p.hex == placement.hex)
    else {
        return 0;
    };
    let before = hidden.iter().take(own);
    elevation
        .placements
        .iter()
        .chain(before)
        .filter(|p| p.role == Role::Door && p.hex == placement.hex && p.art == placement.art)
        .count()
}

/// A prototype's name and description that never name a model path
/// ([`crate::BuildOptions::clean_descriptions`]): the placement's display
/// name, else a short text by its role.
fn clean_text(options: &crate::BuildOptions, placement: &crate::Placement) -> (String, String) {
    if let Some(name) = options
        .display_names
        .get(&placement.reference)
        .map(|n| message_text(n, 128))
        .filter(|n| !n.trim().is_empty())
    {
        return (name.clone(), format!("{name}."));
    }
    let (name, description) = match placement.role {
        Role::WallStrip => ("Wall", "A wall."),
        Role::Scenery => ("Scenery", "Part of the surroundings."),
        Role::Door => ("Door", "A door."),
        Role::Container => ("Container", "A container."),
        Role::Item => ("Item", "An item."),
        Role::FloorPiece => ("Floor", "The floor."),
    };
    (name.to_owned(), description.to_owned())
}

/// The AI packet for this layer's critters, and a note when it fell back.
fn critter_packet(
    base_files: &BTreeMap<String, Vec<u8>>,
    packet: Option<i32>,
) -> Result<(i32, Option<String>), BuildError> {
    let ai_txt = base_files.get(AI_TXT);
    match (packet, ai_txt) {
        (Some(packet), Some(table)) => {
            if critters::has_ai_packet(table, packet)? {
                Ok((packet, None))
            } else {
                Err(BuildError::Input(format!(
                    "critter AI packet {packet} is not in the base {AI_TXT}; the engine would \
                     use the table's first packet instead"
                )))
            }
        }
        (Some(packet), None) => Ok((packet, None)),
        (None, Some(table)) => Ok((critters::choose_ai_packet(table)?, None)),
        (None, None) => Ok((
            critters::FALLBACK_AI_PACKET,
            Some(format!(
                "no base {AI_TXT}: critters use AI packet {}",
                critters::FALLBACK_AI_PACKET
            )),
        )),
    }
}

/// A critter's creature ([`crate::BuildOptions::creatures`]): by its own
/// reference, else (a presence copy) by its original's.
fn creature_of<'o>(
    options: &'o crate::BuildOptions,
    critter: &crate::CritterPlacement,
) -> Option<&'o crate::Creature> {
    options.creatures.get(&critter.reference).or_else(|| {
        critter
            .presence_of
            .as_ref()
            .and_then(|original| options.creatures.get(original))
    })
}

/// Whether a critter starts knocked out ([`crate::BuildOptions::knocked_out`]).
fn starts_knocked_out(options: &crate::BuildOptions, critter: &crate::CritterPlacement) -> bool {
    options.knocked_out.contains(&critter.reference)
        || critter
            .presence_of
            .as_ref()
            .is_some_and(|original| options.knocked_out.contains(original))
}

/// The prototype of a creature no catalogue entry names: its fighter, with
/// the layer's packet and team unless it keeps its own (then checked as a
/// catalogue's are).
fn creature_proto(
    creature: &crate::Creature,
    critter: &crate::CritterPlacement,
    layer: (i32, i32),
    ai_txt: Option<&[u8]>,
) -> Result<(String, crate::loot_build::CritterProto), BuildError> {
    let mut spec = creature.fighter.clone();
    if creature.keep_ai {
        let owner = format!("critter {}", critter.reference);
        let (ai, team) = (spec.critter.ai_packet, spec.critter.team);
        if team <= 0 {
            return Err(BuildError::Input(format!(
                "{owner}: team {team} is not allowed: team 0 is the player's and teams are not \
                 negative"
            )));
        }
        if ai < 0 {
            return Err(BuildError::Input(format!(
                "{owner}: AI packet {ai} is negative"
            )));
        }
        if let Some(table) = ai_txt
            && !critters::has_ai_packet(table, ai)?
        {
            return Err(BuildError::Input(format!(
                "{owner}: AI packet {ai} is not in the base {AI_TXT}; the engine would use the \
                 table's first packet instead"
            )));
        }
    } else {
        spec.critter.ai_packet = layer.0;
        spec.critter.team = layer.1;
    }
    Ok((
        format!("creature {spec:?}"),
        crate::loot_build::CritterProto::Fighter(Box::new(spec)),
    ))
}

/// Prototype message text for a critter's description: printable ASCII as
/// for names, or the name when it is blank.
fn critter_description(description: &str, name: &str) -> String {
    if description.trim().is_empty() {
        name.to_owned()
    } else {
        message_text(description, 512)
    }
}

/// The largest contributors among `labels`, at most ten.
fn largest(labels: impl IntoIterator<Item = String>) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for label in labels {
        *counts.entry(label).or_default() += 1;
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(10);
    out
}

/// A square's floor art index: its library tile's, or the blank tile for
/// [`BLANK_SQUARE`].
fn floor_of(tile_index: &[u16], library: u16) -> u16 {
    if library == BLANK_SQUARE {
        BLANK_TILE
    } else {
        tile_index[usize::from(library)]
    }
}

fn tile_word(floor: u16) -> TilePair {
    // Roof index 1: not drawn.
    let word = 0x0001_0000 | u32::from(floor & 0x0fff);
    TilePair { stored: word, word }
}

/// An exit grid on `elevation` (its list slot) leading to `map` at hex
/// `to`, elevation `to_elevation`, facing `facing`.
#[allow(clippy::too_many_arguments)]
fn exit_object(
    id: u32,
    fid: Fid,
    hex: i32,
    elevation: u8,
    flags: BasicFlags,
    map: i32,
    to: i32,
    to_elevation: u8,
    facing: u8,
) -> MapObject {
    let mut object = plain_object(id, EXIT_GRID_PID, fid, hex, elevation, flags);
    object.state = ObjectState::Other {
        word: 0,
        detail: ObjectDetail::ExitGrid {
            map,
            hex: to,
            elevation: i32::from(to_elevation),
            orientation: i32::from(facing),
        },
    };
    object
}

/// One elevation's objects read by the engine's movement rule: its
/// components that hold a walkable hex, and where the entrance (`main`),
/// exits, returns and `critters` are in them.
fn component_report(
    objects: &[MapObject],
    walkable: &[bool],
    main_hex: Option<i32>,
    door_exits: &[DoorExit],
    critters: &[PlacedCritter],
) -> ComponentReport {
    let blocked = islands::engine_blocked(objects);
    let comps =
        islands::components(|h| !blocked[h as usize]).retain_holding(|h| walkable[h as usize]);
    let leaked = (0..HEXES as i32)
        .filter(|h| comps.of(*h).is_some() && !walkable[*h as usize])
        .count();
    let mut exits: Vec<ExitComponents> = door_exits
        .iter()
        .map(|exit| ExitComponents {
            door: exit.door.clone(),
            door_hex: exit.door_hex,
            grids: exit
                .grid_hexes
                .iter()
                .map(|hex| (*hex, comps.of(*hex)))
                .collect(),
            return_hex: exit.return_hex,
            return_component: comps.of(exit.return_hex),
        })
        .collect();
    exits.sort_by(|a, b| a.door.cmp(&b.door).then(a.door_hex.cmp(&b.door_hex)));
    ComponentReport {
        sizes: comps.sizes().to_vec(),
        first_hexes: (0..comps.len())
            .filter_map(|id| comps.first_hex(id))
            .collect(),
        main: match main_hex {
            Some(hex) => comps.of(hex),
            None => (!comps.is_empty()).then_some(0),
        },
        exits,
        critters: critters
            .iter()
            .map(|critter| CritterComponent {
                reference: critter.reference.clone(),
                hex: critter.hex,
                component: comps.around(critter.hex),
            })
            .collect(),
        leaked,
    }
}

/// Target B: one elevation's written objects with every door taken as open
/// (the engine opens a door on use, and a closed door rightly separates
/// two rooms): its walkable components, against `closed` (the elevation's
/// [`ComponentReport`] with the doors closed), and the people outside the
/// entrance's component even so. `None` when the elevation holds no door.
fn door_components(
    objects: &[MapObject],
    walkable: &[bool],
    main_hex: Option<i32>,
    critters: &[PlacedCritter],
    sources: &[crate::CritterPlacement],
    closed: &ComponentReport,
) -> Option<String> {
    let is_door = |o: &MapObject| {
        matches!(
            o.state,
            ObjectState::Other {
                detail: ObjectDetail::Door(_),
                ..
            }
        )
    };
    let doors: BTreeSet<i32> = objects
        .iter()
        .filter(|o| is_door(o))
        .filter_map(|o| o.hex)
        .collect();
    if doors.is_empty() {
        return None;
    }
    let others: Vec<MapObject> = objects.iter().filter(|o| !is_door(o)).cloned().collect();
    let blocked = islands::engine_blocked(&others);
    let comps = islands::components(|h| !blocked[h as usize])
        .retain_holding(|h| walkable[h as usize] && !doors.contains(&h));
    let main = match main_hex {
        Some(hex) => comps.of(hex),
        None => (!comps.is_empty()).then_some(0),
    };
    let sizes: Vec<String> = comps
        .sizes()
        .iter()
        .take(6)
        .map(ToString::to_string)
        .collect();
    let mut outside: Vec<String> = critters
        .iter()
        .filter(|c| main.is_none() || comps.around(c.hex) != main)
        .map(|c| {
            let name = sources
                .get(c.index)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            if name.is_empty() {
                c.reference.clone()
            } else {
                format!("{name} ({})", c.reference)
            }
        })
        .collect();
    outside.sort();
    Some(format!(
        "walkable components with the doors open: {} (largest {}), the entrance's holds {} \
         hexes; with the doors closed: {}; people outside the entrance's component with the \
         doors open: {}",
        comps.len(),
        if sizes.is_empty() {
            "none".to_owned()
        } else {
            sizes.join(", ")
        },
        main.and_then(|m| comps.sizes().get(m))
            .copied()
            .unwrap_or(0),
        closed.sizes.len(),
        if outside.is_empty() {
            "none".to_owned()
        } else {
            outside.join(", ")
        }
    ))
}

fn header_name(stem: &str) -> Result<String, BuildError> {
    let name = format!("{}.MAP", stem.to_ascii_uppercase());
    if name.len() > MAP_NAME_BYTES {
        return Err(BuildError::Input(format!("map name {name} is too long")));
    }
    Ok(name)
}

/// The single-map adapter (`DESIGN-levels.md` (f)).
pub(crate) fn build(input: &BuildInput) -> Result<Built, BuildError> {
    let mut options = input.options.clone();
    let interior = options.interior.take();
    let layer_options = LayerOptions {
        standalone: options.standalone,
        write_maps_txt: options.write_maps_txt,
        critter_ai_packet: options.critter_ai_packet,
        critter_team: options.critter_team,
        isolated: interior.is_some(),
        link_doors: false,
        catalogue: options.catalogue.clone(),
        close_unreached: options.close_unreached,
        prune_dead_end_stairs: false,
        extended_art: options.extended_art,
        ..LayerOptions::default()
    };
    let layer = LayerInput {
        landing: None,
        layer_id: input.layer_id,
        layer_name: input.layer_name,
        base_files: input.base_files,
        critter_art: input.critter_art,
        maps: vec![MapInput {
            map_name: input.map_name,
            map_number: input.map_number,
            window: input.window,
            projection: input.projection,
            elevations: vec![ElevationInput {
                sampler: input.sampler,
                ground: input.ground,
                art: input.art,
                placements: input.placements,
                blocked_hexes: input.blocked_hexes,
                interior,
                level: options.level.take(),
                backdrop: options.backdrop.take(),
            }],
            entrance_elevation: None,
            cells: input.cells,
            critters: input.critters,
            options,
        }],
        stairs: Vec::new(),
        options: layer_options,
    };
    let built = build_layer(&layer)?;
    let mut map = built
        .maps
        .into_iter()
        .next()
        .ok_or_else(|| BuildError::Input("the layer holds no map".into()))?;
    Ok(Built {
        layer: built.layer,
        walkable: map.walkable.swap_remove(0),
        report: map.report,
        objects: map.objects,
        loot: built.loot,
        furniture: map.furniture,
        backdrop: map.backdrop,
        routes: map.routes,
        places_off_cuts: map.places_off_cuts,
    })
}

/// A district map's account: its counts and its seams, by elevation and
/// destination.
fn district_report(
    plans: &[crate::plan::MapPlan],
    m: usize,
    d: &crate::plan::DistrictState,
) -> crate::districts::DistrictReport {
    use crate::districts::{SeamCrossing, SeamReport};
    let plan = &plans[m];
    let counts: Vec<_> = plan.elevations.iter().map(|e| e.district_counts).collect();
    let mut seams: BTreeMap<(u8, usize), SeamReport> = BTreeMap::new();
    for (e, elevation) in plan.elevations.iter().enumerate() {
        for link in elevation
            .links
            .iter()
            .filter(|l| l.kind == crate::LinkKind::Seam)
        {
            let (dm, _, hex, facing) = link.to;
            let to = plans[dm].district.as_ref().map_or(0, |x| x.build.index);
            seams
                .entry((e as u8, to))
                .or_insert_with(|| SeamReport {
                    elevation: e as u8,
                    to_district: to,
                    to_file: format!("maps/{}.map", plans[dm].stem),
                    to_number: plans[dm].number,
                    crossings: Vec::new(),
                })
                .crossings
                .push(SeamCrossing {
                    grid_hexes: link.grid.clone(),
                    arrival_hex: hex,
                    arrival_orientation: facing,
                });
        }
    }
    crate::districts::DistrictReport {
        split: d.build.split.name.clone(),
        index: d.build.index,
        owned_walkable: counts.iter().map(|c| c.owned_walkable).collect(),
        clipped: counts.iter().map(|c| c.clipped).collect(),
        foreign_walkable: counts.iter().map(|c| c.foreign).collect(),
        unowned_walkable: counts.iter().map(|c| c.unowned).collect(),
        owned_hexes: d.owned_hexes,
        context_hexes: d.context_hexes,
        blanked_squares: d.blanked_squares,
        dropped_placements: counts.iter().map(|c| c.dropped).sum(),
        context_placements: counts.iter().map(|c| c.context).sum(),
        other_critters: d.other_critters.clone(),
        seams: seams.into_values().collect(),
    }
}

/// A stub map planned for a door leading outside the build.
struct Stub {
    owner: usize,
    elevation: usize,
    door: String,
    /// Indices into the owner elevation's `door_exits`.
    exits: Vec<usize>,
    stem: String,
    number: u32,
}

pub(crate) fn build_layer(input: &LayerInput) -> Result<BuiltLayer, BuildError> {
    if input.maps.is_empty() {
        return Err(BuildError::Input("a layer needs at least one map".into()));
    }
    let single = input.maps.len() == 1 && input.maps[0].elevations.len() == 1;
    let several_maps = input.maps.len() > 1;
    let options = &input.options;
    plan::validate_base(input)?;
    for map in &input.maps {
        plan::validate_map(map, input, !single)?;
    }
    crate::links::validate_stairs(&input.stairs, &input.maps)?;
    if let Some(map) = input.maps.iter().find(|m| m.options.hub.is_some())
        && (!options.link_doors || options.isolated)
    {
        return Err(BuildError::Input(format!(
            "map {} is part of a town-map hub, which needs LayerOptions::link_doors (and no \
             isolated layer)",
            map.map_name
        )));
    }
    if options.isolated && !input.stairs.is_empty() {
        return Err(BuildError::Input(
            "an isolated layer holds no exit grid, so it takes no stairs".into(),
        ));
    }
    let mut stems = Vec::new();
    for map in &input.maps {
        let stem = map_stem(map.map_name)?;
        if let Some(other) = stems.iter().position(|s| *s == stem) {
            return Err(BuildError::Input(format!(
                "maps {} and {} share the file stem {stem}",
                input.maps[other].map_name, map.map_name
            )));
        }
        stems.push(stem);
    }
    let mut builder = LayerBuilder::new(
        input.layer_id,
        input.layer_name,
        input.base_files,
        options.standalone,
        options.write_maps_txt,
        options.extended_art,
    )?;

    // Map numbers: given ones honoured, the rest the next free ones.
    let first_number = builder.first_number;
    let mut used: BTreeSet<u32> = BTreeSet::new();
    for map in &input.maps {
        if let Some(number) = map.map_number {
            if number < first_number {
                return Err(BuildError::Input(format!(
                    "map number {number} is below {first_number}, the first one a layer may \
                     register here"
                )));
            }
            if !used.insert(number) {
                return Err(BuildError::Input(format!(
                    "map number {number} is given to two maps"
                )));
            }
        }
    }
    let mut next = first_number;
    let mut numbers = Vec::new();
    for map in &input.maps {
        numbers.push(match map.map_number {
            Some(number) => number,
            None => {
                while used.contains(&next) {
                    next = next
                        .checked_add(1)
                        .ok_or_else(|| BuildError::Input("map numbers overflow".into()))?;
                }
                used.insert(next);
                next
            }
        });
    }

    // Phase A.
    let mode = if options.isolated {
        DoorMode::Isolated
    } else if options.link_doors {
        DoorMode::Linked
    } else {
        DoorMode::Stubs
    };
    let index = CellIndex::new(&input.maps);
    let mut references: BTreeMap<String, mir::Reference> = BTreeMap::new();
    if mode == DoorMode::Linked {
        for map in &input.maps {
            for cell in map.cells {
                for reference in &cell.references {
                    references
                        .entry(reference.form.to_string())
                        .or_insert_with(|| reference.clone());
                }
            }
        }
    }
    let mut plans = Vec::new();
    for (m, map) in input.maps.iter().enumerate() {
        plans.push(plan::plan_map(
            map,
            stems[m].clone(),
            numbers[m],
            mode,
            &index,
            &references,
            single,
        )?);
    }
    // Phase B.
    // The coherent-routes plans (crate::routes): pockets closed, stairs
    // collapsed.
    let collapsed = crate::routes::apply(&mut plans, input);
    crate::links::resolve(&mut plans, input, &index, &collapsed)?;
    // Phase C: islands and entrances, then the sprite sets, then critters.
    // Every map's failure at once (`map <stem>: ...; map <other>: ...`), so
    // that a caller rebuilding the maps that failed finds them in one build.
    let mut unplaced: Vec<String> = Vec::new();
    for (m, plan) in plans.iter_mut().enumerate() {
        match plan::reconnect(plan, m) {
            Ok(()) => {}
            Err(BuildError::NoWalkableHex) if !single => {
                let walkable: Vec<String> = plan
                    .elevations
                    .iter()
                    .map(|e| e.walkable.iter().filter(|w| **w).count().to_string())
                    .collect();
                unplaced.push(format!(
                    "map {}: no walkable hex is left for the entrance (walkable hexes by \
                     elevation: {})",
                    plan.input.map_name,
                    walkable.join(" / ")
                ));
            }
            Err(other) => return Err(other),
        }
    }
    if !unplaced.is_empty() {
        return Err(BuildError::Input(unplaced.join("; ")));
    }
    crate::links::retarget_to_entrances(&mut plans);
    // Target B: a way through every inner door's frame (crate::exits,
    // `door_passages`), before reach is judged.
    for plan in &mut plans {
        let audits = crate::exits::door_passages(plan);
        if audits.is_empty() {
            continue;
        }
        let joins = audits
            .iter()
            .filter(|a| a.verdict == crate::exits::DoorVerdict::Joins)
            .count();
        let around = audits
            .iter()
            .filter(|a| a.verdict == crate::exits::DoorVerdict::AlreadyJoined)
            .count();
        let opened: usize = audits.iter().map(|a| a.opened.len()).sum();
        let walls = audits.iter().filter(|a| a.wall_on_hex).count();
        plan.notes.push(format!(
            "inner doors: {} on painted elevations; {joins} join two walkable sides ({opened} \
             hexes opened across their frames), {around} stand where the ground joins both \
             sides without them, {} connect no two walkable sides; {walls} wall blockers taken \
             off door hexes",
            audits.len(),
            audits.len() - joins - around
        ));
        plan.notes
            .extend(audits.iter().map(crate::exits::DoorAudit::line));
    }
    // Target B: a stair landing walled off from its floor gets a way out
    // through the painted wall (crate::landings).
    for (m, plan) in plans.iter_mut().enumerate() {
        let joins = crate::landings::join_landings(plan, m);
        plan.notes
            .extend(joins.iter().map(crate::landings::LandingJoin::line));
    }
    // Hub maps: every arrival keeps a way out and off the exit grids
    // (crate::hub notes, "Arrivals").
    crate::links::settle_hub_arrivals(&mut plans);
    // Every passage is open now: no door's exit grid on the only way.
    for plan in &mut plans {
        crate::ways::keep_ways(plan);
        // What closes a way, with the ways as they are now.
        crate::closers::plan_closers(plan);
    }
    // Islands, diagnosed before anything is closed (crate notes, "Reach").
    let diagnoses: Vec<Vec<Vec<crate::reach::IslandDiagnosis>>> = plans
        .iter()
        .map(|plan| {
            (0..plan.elevations.len())
                .map(|e| {
                    let main_hex = if e == plan.entrance_elevation {
                        plan.entrance_hex()
                    } else {
                        plan.elevations[e].arrivals.first().map(|(hex, _)| *hex)
                    };
                    crate::reach::diagnose(plan, e, main_hex)
                })
                .collect()
        })
        .collect();
    // What the start cannot reach.
    if options.close_unreached {
        crate::reach::close_unreached(&mut plans);
    }
    // Each route destination against the builder's own reach.
    crate::routes::check(&mut plans);
    // Nothing to pick up on a link's hexes (crate notes, "Link clearance").
    let mut landed = Vec::new();
    for (m, plan) in plans.iter_mut().enumerate() {
        crate::clearance::move_off_links(plan);
        crate::clearance::move_hidden_off_links(plan);
        // Where everything stands now: no exit on the way to it.
        crate::ways::off_walks(plan);
        // A way out beside a landing far from the others.
        if let Some(rules) = &input.landing {
            landed.push(crate::arrival_exits::plan_exits(plan, m, rules.landing));
        }
    }
    // Ground a window cuts off, with every exit of the layer in place.
    if let Some(rules) = &input.landing {
        crate::cut_off::plan_entrances(&mut plans, rules, &landed);
    }
    // Link cues in the floor art, when asked (crate::marks).
    let cue_grounds = crate::marks::draw(&mut plans, &builder);
    let cue_inputs = crate::marks::inputs(&plans, &cue_grounds);
    crate::marks::apply(&mut plans, &cue_inputs);
    // The catalogue, checked against every plan before anything is
    // written.
    let mut loot = match &options.catalogue {
        Some(catalogue) => Some(Loot::prepare(catalogue, input, &plans)?),
        None => None,
    };
    let figure_sets: BTreeSet<usize> = loot
        .as_ref()
        .map_or_else(BTreeSet::new, |l| l.figure_sets.clone());
    let mut critter_files: BTreeMap<usize, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    let wanted_sets = input
        .maps
        .iter()
        .flat_map(|map| map.critters.iter().map(|c| c.art))
        .chain(options.moulds.iter().map(|m| m.critter.art))
        .chain(figure_sets.iter().copied());
    for art in wanted_sets {
        if let std::collections::btree_map::Entry::Vacant(slot) = critter_files.entry(art) {
            slot.insert(critters::checked_art(art, &input.critter_art[art])?);
        }
    }
    for plan in &mut plans {
        plan::place_critters(plan);
        plan::place_hidden_critters(plan);
        crate::edge::place(plan);
        // Target B, last: what Phase C and the people left without a way
        // (plan::last_approaches).
        plan::last_approaches(plan);
    }
    let any_spot = plans.iter().any(|p| {
        p.elevations
            .iter()
            .any(|e| !e.spots.is_empty() || !e.hidden_spots.is_empty())
    }) || !options.moulds.is_empty();
    let used_sets: BTreeSet<usize> = plans
        .iter()
        .flat_map(|p| {
            p.elevations.iter().flat_map(|e| {
                e.spots
                    .iter()
                    .chain(e.hidden_spots.iter())
                    .map(|s| p.input.critters[s.index].art)
            })
        })
        .chain(options.moulds.iter().map(|m| m.critter.art))
        .chain(figure_sets.iter().copied())
        .collect();
    let mut critter_list = None;
    let mut critter_ai = (0, 0);
    let mut packet_note = None;
    if any_spot || !figure_sets.is_empty() {
        let list = match input.base_files.get(CRITTER_LIST_PATH) {
            Some(bytes) => {
                CritterList::from_base(bytes).map_err(|e| base_error(CRITTER_LIST_PATH, e))?
            }
            None => CritterList::new(),
        };
        let requested = list.len() + used_sets.len();
        if requested > FID_INDEX_CAP {
            return Err(BuildError::FidBudget {
                category: "critters",
                cap: FID_INDEX_CAP,
                base: list.len(),
                requested,
                largest: largest(
                    used_sets
                        .iter()
                        .map(|art| input.critter_art[*art].label.clone()),
                ),
            });
        }
        critter_list = Some(list);
        builder.lists.load_critters(input.base_files)?;
        let (packet, note) = critter_packet(input.base_files, options.critter_ai_packet)?;
        packet_note = note;
        critter_ai = (packet, options.critter_team);
    }

    // The FID budget of the whole layer, checked before anything is
    // written.
    let mut unique: BTreeSet<crate::layer::ArtKey> = BTreeSet::new();
    let mut new_labels: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    let mut duplicates = vec![0usize; plans.len()];
    for (m, plan) in plans.iter().enumerate() {
        for elevation in &plan.elevations {
            for image in elevation.input.art {
                if unique.insert(art_key(image)) {
                    new_labels
                        .entry(art_category(image.category))
                        .or_default()
                        .push(if several_maps {
                            plan.stem.clone()
                        } else {
                            image.source.clone()
                        });
                } else {
                    duplicates[m] += 1;
                }
            }
        }
    }
    let tile_pad = builder.tile_pad();
    // An interior's all-transparent library tiles are the blank tile.
    let blank_tiles: Vec<Vec<Vec<bool>>> = plans
        .iter()
        .map(|plan| {
            plan.elevations
                .iter()
                .map(|elevation| {
                    elevation
                        .input
                        .ground
                        .tiles
                        .iter()
                        .map(|tile| {
                            // A painted elevation writes no tile at all.
                            elevation.input.backdrop.is_some()
                                || (elevation.input.interior.is_some()
                                    && tile.iter().all(|p| *p == 0))
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let mut seen_tiles: BTreeSet<&[u8]> = BTreeSet::new();
    let mut tile_labels = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let mut group = Vec::new();
            for (tile, blank) in elevation.input.ground.tiles.iter().zip(&blank_tiles[m][e]) {
                if *blank {
                    continue;
                }
                if !seen_tiles.contains(tile.as_slice()) {
                    tile_labels.push(if several_maps {
                        format!("{} ground tiles", plan.stem)
                    } else {
                        "ground tiles".to_owned()
                    });
                }
                group.push(tile.as_slice());
            }
            seen_tiles.extend(group);
        }
    }
    // Target B's under-floor tiles (crate::UnderFloor), after every ground
    // library, each distinct tile once across the layer.
    let under_used: Vec<Vec<Option<Vec<bool>>>> = plans
        .iter()
        .map(|plan| {
            plan.elevations
                .iter()
                .map(|elevation| {
                    let under = elevation.input.backdrop.as_ref()?.under_floor.as_ref()?;
                    let mut used = vec![false; under.tiles.len()];
                    for (square, value) in under.squares.iter().enumerate() {
                        if elevation.blank_squares.as_ref().is_some_and(|b| b[square]) {
                            continue;
                        }
                        if let Some(tile) = under.tile_of(*value) {
                            used[tile] = true;
                        }
                    }
                    Some(used)
                })
                .collect()
        })
        .collect();
    // Each distinct one (not a ground tile) with the squares that draw it,
    // first seen first, and the stem of the map that names it first; then
    // the layer-wide cap (crate::under_cap).
    let mut fresh: Vec<(&[u8], usize)> = Vec::new();
    let mut fresh_stem: Vec<&str> = Vec::new();
    let mut fresh_at: BTreeMap<&[u8], usize> = BTreeMap::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let (Some(used), Some(under)) = (
                &under_used[m][e],
                elevation
                    .input
                    .backdrop
                    .as_ref()
                    .and_then(|b| b.under_floor.as_ref()),
            ) else {
                continue;
            };
            let mut squares = vec![0usize; under.tiles.len()];
            for (square, value) in under.squares.iter().enumerate() {
                if elevation.blank_squares.as_ref().is_some_and(|b| b[square]) {
                    continue;
                }
                if let Some(tile) = under.tile_of(*value).filter(|t| *t < squares.len()) {
                    squares[tile] += 1;
                }
            }
            for ((tile, used), n) in under.tiles.iter().zip(used).zip(squares) {
                if !*used || seen_tiles.contains(tile.as_slice()) {
                    continue;
                }
                match fresh_at.get(tile.as_slice()) {
                    Some(&k) => fresh[k].1 += n,
                    None => {
                        fresh_at.insert(tile.as_slice(), fresh.len());
                        fresh.push((tile.as_slice(), n));
                        fresh_stem.push(plan.stem.as_str());
                    }
                }
            }
        }
    }
    let any_under = under_used.iter().flatten().any(Option::is_some);
    let under_free = FID_INDEX_CAP
        .saturating_sub(builder.lists.art_base[&ART_TILES] + tile_pad + tile_labels.len());
    let capped = crate::under_cap::cap_tiles(
        &fresh,
        options.under_floor_tile_cap,
        under_free,
        options.under_floor_palette.as_deref(),
    );
    for tile in &capped.kept {
        seen_tiles.insert(tile);
        let stem = fresh_stem[fresh_at[tile]];
        tile_labels.push(if several_maps {
            format!("{stem} under-floor tiles")
        } else {
            "under-floor tiles".to_owned()
        });
    }
    let under_cap_report = any_under.then(|| capped.report.clone());
    tile_labels.extend(std::iter::repeat_n("ground tiles".to_owned(), tile_pad));
    new_labels.entry(ART_TILES).or_default().extend(tile_labels);
    new_labels
        .entry(ART_SCENERY)
        .or_default()
        .push("invisible blocker".into());
    let any_backdrop = plans
        .iter()
        .any(|p| p.elevations.iter().any(|e| e.input.backdrop.is_some()));
    if any_backdrop {
        new_labels
            .entry(ART_WALLS)
            .or_default()
            .push("backdrop wall blocker".into());
    }
    let any_grid = plans.iter().any(|p| {
        !p.input.options.seamless_borders.is_empty()
            || p.elevations.iter().any(|e| {
                !e.door_exits.is_empty() || !e.links.is_empty() || !e.town_exits.is_empty()
            })
    });
    if any_grid {
        new_labels
            .entry(ART_MISC)
            .or_default()
            .push("exit grid marker".into());
    }
    if let Some(loot) = &loot {
        builder.lists.load_inventory(input.base_files)?;
        loot.budget(&mut unique, &mut new_labels);
    }
    for (category, labels) in &new_labels {
        let base = builder.lists.art_base[category];
        let requested = base + labels.len();
        let cap = if builder.lists.art[category].spills() {
            vault_formats::fid::MAX_EXTENDED_ROW as usize + 1
        } else {
            FID_INDEX_CAP
        };
        if requested > cap {
            return Err(BuildError::FidBudget {
                category: directory(*category),
                cap,
                base,
                requested,
                largest: largest(labels.iter().cloned()),
            });
        }
    }

    // Floor tiles: the reserved positions of an empty list, then each
    // elevation's library in order.
    builder.pad_tiles()?;
    let mut tile_index: Vec<Vec<Vec<u16>>> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        let mut per = Vec::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            per.push(builder.add_tiles(elevation.input.ground.tiles, &blank_tiles[m][e])?);
        }
        tile_index.push(per);
    }
    // Per map and elevation: each under-floor tile's floor index, and the
    // entries it wrote first.
    type UnderIndex = Option<(Vec<u16>, usize)>;
    let mut under_index: Vec<Vec<UnderIndex>> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        let mut per = Vec::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let under = elevation
                .input
                .backdrop
                .as_ref()
                .and_then(|b| b.under_floor.as_ref());
            per.push(match (under, &under_used[m][e]) {
                (Some(under), Some(used)) => {
                    Some(builder.add_under_tiles(&under.tiles, used, &capped.remap)?)
                }
                _ => None,
            });
        }
        under_index.push(per);
    }
    // Sprites, one FRM per distinct image of the layer.
    let mut art_fid: Vec<Vec<Vec<Fid>>> = Vec::new();
    for plan in &plans {
        let mut per = Vec::new();
        for elevation in &plan.elevations {
            let states = &plan.input.options.state_doors;
            let state_art: BTreeSet<usize> = elevation
                .input
                .placements
                .iter()
                .filter(|p| p.role == Role::Door && states.contains(&p.reference))
                .map(|p| p.art)
                .collect();
            let mut fids = Vec::with_capacity(elevation.input.art.len());
            for (i, image) in elevation.input.art.iter().enumerate() {
                fids.push(if state_art.contains(&i) {
                    builder.add_state_door(image)?
                } else {
                    builder.add_sprite(image)?
                });
            }
            per.push(fids);
        }
        art_fid.push(per);
    }
    let blocker_fid = builder.add_marker(ART_SCENERY)?;
    let exit_fid = if any_grid {
        Some(builder.add_marker(ART_MISC)?)
    } else {
        None
    };
    // Target B: one placeholder wall art entry for every wall blocker.
    let wall_fid = if any_backdrop {
        Some(builder.add_marker(ART_WALLS)?)
    } else {
        None
    };
    if let Some(loot) = loot.as_mut() {
        loot.write_art(&mut builder, &art_fid)?;
    }
    let mut art_entries: BTreeMap<String, usize> = BTreeMap::new();
    let mut art_lists: BTreeMap<String, ArtListReport> = BTreeMap::new();
    {
        let lists = &builder.lists;
        for category in &lists.touched_art {
            let added = lists.art[category].rows() - lists.art_base[category];
            art_entries.insert(directory(*category).into(), added);
        }
        for category in BUILD_LISTS {
            let kept = lists.art_base[&category];
            let len = lists.art[&category].len();
            let rows = lists.art[&category].rows();
            art_lists.insert(
                directory(category).into(),
                ArtListReport {
                    replaced: crate::budget::replaced(category, options.standalone),
                    base_entries: lists.art_base_entries[&category],
                    kept,
                    added: rows - kept,
                    free_before: FID_INDEX_CAP - kept,
                    free_after: FID_INDEX_CAP.saturating_sub(len),
                    shipped: lists.touched_art.contains(&category),
                },
            );
        }
    }

    // Critter sprite sets: one list row each, in ascending art index.
    let mut set_art: BTreeMap<usize, (String, Fid)> = BTreeMap::new();
    let mut critter_sets = Vec::new();
    if let Some(list) = critter_list.as_mut() {
        let mut next_stem = 0;
        for art in &used_sets {
            let stem = critters::next_stem(list, &mut next_stem)?;
            let row = list
                .append(&stem)
                .map_err(|e| BuildError::emit(CRITTER_LIST_PATH, e))?;
            let mut files = Vec::new();
            for (suffix, bytes) in &critter_files[art] {
                let path = format!("art/critters/{stem}{suffix}.frm");
                builder
                    .layer
                    .insert(&path, bytes.clone())
                    .map_err(|e| BuildError::emit(path.clone(), e))?;
                files.push(path);
            }
            // The stand and walk FIDs must name the files just written.
            let mut stand = None;
            for animation in [0, 1] {
                let resolved = list
                    .art(row, animation, 0)
                    .map_err(|e| BuildError::emit(CRITTER_LIST_PATH, e))?;
                if !files.contains(&resolved.path) {
                    return Err(BuildError::Input(format!(
                        "critter row {row} animation {animation} resolves to {}, which the \
                         set does not hold",
                        resolved.path
                    )));
                }
                stand.get_or_insert(resolved.fid);
            }
            let stand = stand.ok_or_else(|| BuildError::Input("no stand FID".into()))?;
            set_art.insert(*art, (stem.clone(), stand));
            critter_sets.push(CritterSetReport {
                art: *art,
                label: input.critter_art[*art].label.clone(),
                stem,
                row,
                files,
            });
        }
        builder
            .layer
            .insert(CRITTER_LIST_PATH, list.to_bytes())
            .map_err(|e| BuildError::emit(CRITTER_LIST_PATH, e))?;
        art_entries.insert(directory(ART_CRITTERS).into(), used_sets.len());
        let kept = list.len() - used_sets.len();
        art_lists.insert(
            directory(ART_CRITTERS).into(),
            ArtListReport {
                replaced: false,
                base_entries: kept,
                kept,
                added: used_sets.len(),
                free_before: FID_INDEX_CAP - kept,
                free_after: list.remaining(),
                shipped: true,
            },
        );
    }

    // Catalogue items: one prototype per definition, after the sprite sets
    // (armour figures) and before every other item prototype.
    if let Some(loot) = loot.as_mut() {
        let figures: BTreeMap<usize, Fid> = set_art
            .iter()
            .map(|(art, (_, stand))| (*art, *stand))
            .collect();
        loot.write_items(&mut builder, &figures, input.base_files)?;
    }

    // Prototypes: per map, one per distinct (elevation, art, role,
    // blocking), and with a catalogue per distinct extra (a reference's
    // name, a container's capacity, a door's key); catalogue items lying
    // on the map take their definition's prototype instead.
    // A hidden door on the hex of a like one has its own ([`like_doors`]),
    // made after all the others.
    type ProtoKey = (usize, usize, Role, bool, Option<String>, bool, usize, u8);
    let mut prototypes: Vec<BTreeMap<ProtoKey, (u32, BasicFlags)>> =
        vec![BTreeMap::new(); plans.len()];
    let passes = [false, true].into_iter().flat_map(|own| {
        plans
            .iter()
            .enumerate()
            .map(move |(m, plan)| (own, m, plan))
    });
    for (own, m, plan) in passes {
        let map_protos = &mut prototypes[m];
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for placement in elevation
                .placements
                .iter()
                .chain(elevation.hidden_placements.iter())
            {
                if placement.role == Role::Item
                    && loot
                        .as_ref()
                        .is_some_and(|l| l.is_item(&placement.reference))
                {
                    continue;
                }
                let like = like_doors(elevation, placement);
                if (like > 0) != own {
                    continue;
                }
                let blocking = effective_blocking(placement.role, placement.blocking);
                let extra = loot
                    .as_ref()
                    .and_then(|l| l.extra(&placement.reference, placement.role));
                // A terminal or scripted activator is usable (either target).
                let usable = usable(plan, e, placement);
                let sound = loot
                    .as_ref()
                    .map_or(0, |l| l.opening(&placement.reference, placement.role));
                let key = (
                    e,
                    placement.art,
                    placement.role,
                    blocking,
                    proto_extra(&plan.input.options, placement, extra.as_ref()),
                    usable,
                    like,
                    sound,
                );
                if map_protos.contains_key(&key) {
                    continue;
                }
                if sound != 0 {
                    let door = placement.role == Role::Door;
                    crate::loot_build::add_opening_sounds(
                        &mut builder,
                        door,
                        sound,
                        input.base_files,
                    )?;
                }
                let role = placement.role;
                let fid = art_fid[m][e][placement.art];
                let flags = object_flags(role, blocking);
                let (name, description) = if plan.input.options.clean_descriptions {
                    clean_text(&plan.input.options, placement)
                } else {
                    let source = message_text(&elevation.input.art[placement.art].source, 48);
                    (
                        format!("{} ({source})", role.label()),
                        format!("Converted from {source}."),
                    )
                };
                let common = |pid, message_base| ProtoCommon {
                    pid,
                    fid,
                    message_base,
                    flags,
                    material: material(role),
                };
                let capacity = extra
                    .as_ref()
                    .and_then(|x| x.capacity)
                    .unwrap_or(plan.input.options.container_capacity);
                let door = DoorSpec {
                    key: extra.as_ref().and_then(|x| x.key).unwrap_or(-1),
                    sound,
                    ..DoorSpec::default()
                };
                let make = |common| match role {
                    Role::WallStrip => proto::wall(common),
                    Role::Scenery if usable => proto::scenery(common).map(proto::with_use),
                    Role::Scenery | Role::FloorPiece => proto::scenery(common),
                    Role::Door => proto::door(common, door),
                    Role::Container => {
                        let stats = ItemStats {
                            sound,
                            ..ItemStats::default()
                        };
                        proto::container(common, stats, capacity, false)
                    }
                    Role::Item => proto::misc_item(common, ItemStats::default()),
                };
                let prototype = match extra.as_ref().and_then(|x| x.text.as_ref()) {
                    Some(text) => {
                        builder
                            .lists
                            .add_described(
                                &mut builder.layer,
                                role_category(role),
                                common,
                                make,
                                text,
                            )?
                            .0
                    }
                    None => builder.lists.add_prototype(
                        &mut builder.layer,
                        role_category(role),
                        common,
                        make,
                        &name,
                        &description,
                    )?,
                };
                map_protos.insert(key, (prototype.pid, prototype.flags));
                if let Some(loot) = loot.as_mut() {
                    loot.report.named_prototypes += usize::from(extra.is_some());
                    loot.set.insert(prototype);
                }
            }
        }
    }
    // Containers only scripts make, after every placed one: no other number
    // moves.
    let mut chests = Vec::with_capacity(options.chests.len());
    for chest in &options.chests {
        let mut spots = plans.iter().enumerate().flat_map(|(m, plan)| {
            let elevations = plan.elevations.iter().enumerate();
            elevations.flat_map(move |(e, elevation)| {
                let all = elevation.placements.iter();
                all.chain(&elevation.hidden_placements)
                    .map(move |p| (m, e, p))
            })
        });
        let like = spots.find(|(.., p)| p.role == Role::Container && p.reference == chest.like);
        let Some((m, e, like)) = like else {
            chests.push(None);
            continue;
        };
        let extra = loot
            .as_ref()
            .and_then(|l| l.extra(&chest.reference, Role::Container));
        let capacity = extra
            .as_ref()
            .and_then(|x| x.capacity)
            .unwrap_or(plans[m].input.options.container_capacity);
        let common = |pid, message_base| ProtoCommon {
            pid,
            fid: art_fid[m][e][like.art],
            message_base,
            flags: object_flags(
                Role::Container,
                effective_blocking(Role::Container, like.blocking),
            ),
            material: material(Role::Container),
        };
        let make = |common| proto::container(common, ItemStats::default(), capacity, false);
        let category = role_category(Role::Container);
        let prototype = match extra.as_ref().and_then(|x| x.text.as_ref()) {
            Some(text) => {
                let lists = &mut builder.lists;
                lists
                    .add_described(&mut builder.layer, category, common, make, text)?
                    .0
            }
            None => builder.lists.add_prototype(
                &mut builder.layer,
                category,
                common,
                make,
                "Container",
                "A container.",
            )?,
        };
        chests.push(Some(crate::MouldReport {
            reference: chest.reference.clone(),
            pid: prototype.pid,
            kit: loot
                .as_ref()
                .map_or_else(Vec::new, |l| l.contents(&chest.reference)),
        }));
        if let Some(loot) = loot.as_mut() {
            loot.report.named_prototypes += usize::from(extra.is_some());
            loot.set.insert(prototype);
        }
    }
    let blocker = builder.lists.add_prototype(
        &mut builder.layer,
        Category::Scenery,
        |pid, message_base| ProtoCommon {
            pid,
            fid: blocker_fid,
            message_base,
            flags: BLOCKER_FLAGS,
            material: Material::Stone,
        },
        proto::scenery,
        "Impassable ground",
        "You cannot go that way.",
    )?;
    // Target B: one wall prototype, blocking movement, sight and shots as
    // a blocking wall strip does; the backdrop draws it.
    let wall_blocker = match wall_fid {
        Some(fid) => {
            let (prototype, file) = builder.lists.add_prototype_file(
                &mut builder.layer,
                Category::Wall,
                |pid, message_base| ProtoCommon {
                    pid,
                    fid,
                    message_base,
                    flags: object_flags(Role::WallStrip, true),
                    material: Material::Stone,
                },
                proto::wall,
                "Wall",
                "A wall.",
            )?;
            Some((prototype, file, fid))
        }
        None => None,
    };
    // What closes a way (crate::closers): one prototype per thing that
    // closes the same hex, so that a script finds each one's own object.
    let sharing = plans
        .iter()
        .flat_map(|plan| &plan.elevations)
        .map(|e| crate::closers::most_on_one_hex(&e.closed_ways))
        .max()
        .unwrap_or(0);
    let mut way_blockers = Vec::with_capacity(sharing);
    for _ in 0..sharing {
        way_blockers.push(builder.lists.add_prototype(
            &mut builder.layer,
            Category::Scenery,
            |pid, message_base| ProtoCommon {
                pid,
                fid: blocker_fid,
                message_base,
                flags: BLOCKER_FLAGS,
                material: Material::Stone,
            },
            proto::scenery,
            "Closed way",
            "The way is closed.",
        )?);
    }
    let exit_flags = ObjectFlags::DECAL.bits();
    if let Some(exit_fid) = exit_fid {
        // Exit grids are misc PIDs 16 to 23 by number: a base list that
        // already reaches position 16 keeps its own; a shorter one is
        // padded with placeholder misc prototypes up to it.
        let misc_len = builder.lists.protos[&Category::Misc].len();
        if misc_len < 16 {
            let grid = proto::exit_grid(0, exit_fid, proto::NO_MESSAGE)
                .map_err(|e| BuildError::emit("proto/misc", e))?;
            for _ in misc_len..15 {
                let template = grid.clone();
                builder
                    .lists
                    .add_raw_prototype(&mut builder.layer, Category::Misc, |pid| {
                        Ok(Prototype { pid, ..template })
                    })?;
            }
            let placed =
                builder
                    .lists
                    .add_raw_prototype(&mut builder.layer, Category::Misc, |_| Ok(grid))?;
            if placed.pid != EXIT_GRID_PID {
                return Err(BuildError::Input(format!(
                    "the exit-grid prototype landed at PID {:#010x}",
                    placed.pid
                )));
            }
        }
    }

    // Critter prototypes: one per distinct character, in placement order
    // (maps, elevations, spots); with a catalogue, per distinct fighter
    // spec, AI packet and team too.
    type CritterKey = (usize, String, String, i32, bool, Option<String>, [bool; 2]);
    let mut critter_protos: BTreeMap<CritterKey, Prototype> = BTreeMap::new();
    let mut critter_prototypes = Vec::new();
    let mut spot_keys: Vec<Vec<Vec<CritterKey>>> = plans
        .iter()
        .map(|plan| vec![Vec::new(); plan.elevations.len()])
        .collect();
    let mut mould_keys: Vec<CritterKey> = Vec::new();
    let ai_table = input.base_files.get(AI_TXT).map(Vec::as_slice);
    // Everybody who stands somewhere, then those only scripts make.
    let mut wanted = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for spot in elevation.spots.iter().chain(elevation.hidden_spots.iter()) {
                let critter = &plan.input.critters[spot.index];
                // A person the player can talk to, and one who trades
                // (either target).
                let flags = plan
                    .input
                    .options
                    .interaction
                    .as_ref()
                    .map_or([false; 2], |i| {
                        [&i.talk, &i.barter].map(|set| set.contains(&critter.reference))
                    });
                let creature = creature_of(&plan.input.options, critter);
                wanted.push((Some((m, e)), critter, creature, flags));
            }
        }
    }
    for mould in &options.moulds {
        let flags = [mould.talk, false];
        wanted.push((None, &mould.critter, mould.creature.as_ref(), flags));
    }
    for (spot, critter, creature, flags) in wanted {
        let name = message_text(&critter.name, 128);
        let description = critter_description(&critter.description, &name);
        // A hidden person (a copy, or one a script enables later) takes its
        // catalogue entry too: the same kit, side and inventory as when
        // shown.
        let kit = match &loot {
            Some(loot) => loot.critter_proto(critter, creature, critter_ai, ai_table)?,
            None => None,
        };
        // A creature the catalogue does not name (crate notes, "Creatures").
        let own = match (&kit, creature) {
            (None, Some(creature)) => {
                Some(creature_proto(creature, critter, critter_ai, ai_table)?)
            }
            _ => None,
        };
        let [talk, barter] = flags;
        let key = (
            critter.art,
            name.clone(),
            description.clone(),
            critter.hit_points,
            critter.female,
            kit.as_ref()
                .or(own.as_ref())
                .map(|(label, _)| label.clone()),
            flags,
        );
        match spot {
            Some((m, e)) => spot_keys[m][e].push(key.clone()),
            None => mould_keys.push(key.clone()),
        }
        if critter_protos.contains_key(&key) {
            continue;
        }
        let (stem, stand) = set_art[&critter.art].clone();
        let mut spec = CritterSpec::human(critter.hit_points, critter_ai.0, critter_ai.1);
        spec.female = critter.female;
        let (prototype, file) = builder.lists.add_prototype_file(
            &mut builder.layer,
            Category::Critter,
            |pid, message_base| ProtoCommon {
                pid,
                fid: stand,
                message_base,
                flags: ObjectFlags::SOLID,
                material: Material::default(),
            },
            |common| {
                let made = match kit.as_ref().or(own.as_ref()) {
                    Some((_, kit)) => kit.make(common),
                    None => critter_prototype(common, &spec),
                };
                let made = if talk {
                    made.map(proto::with_talk)
                } else {
                    made
                };
                if barter {
                    made.map(proto::with_barter)
                } else {
                    made
                }
            },
            &name,
            &description,
        )?;
        critter_prototypes.push(CritterPrototypeReport {
            pid: prototype.pid,
            file,
            stem,
            name,
            description,
            hit_points: kit
                .as_ref()
                .or(own.as_ref())
                .map_or(critter.hit_points, |(_, kit)| kit.hit_points()),
            female: kit
                .as_ref()
                .or(own.as_ref())
                .map_or(critter.female, |(_, kit)| kit.female()),
        });
        if let Some(loot) = loot.as_mut() {
            loot.report.critter_prototypes += usize::from(kit.is_some());
            loot.set.insert(prototype.clone());
        }
        critter_protos.insert(key, prototype);
    }

    let mut moulds = Vec::with_capacity(mould_keys.len());
    for (mould, key) in options.moulds.iter().zip(&mould_keys) {
        let kit = match &loot {
            Some(loot) => loot.kit(&mould.critter, &critter_files[&mould.critter.art]),
            None => Vec::new(),
        };
        moulds.push(crate::MouldReport {
            reference: mould.critter.reference.clone(),
            pid: critter_protos[key].pid,
            kit,
        });
    }

    // Stub maps: per owning map, one per door (sorted by form key),
    // numbered after every real map.
    let mut stubs: Vec<Stub> = Vec::new();
    let mut stub_number = numbers.iter().copied().max().unwrap_or(first_number);
    // Stub indexes count on over maps whose stems share their first four
    // letters (the districts of one split, `megaton` and `megaton2`), so
    // their stubs never collide; a map alone counts from 0 as before.
    let mut next_stub: BTreeMap<String, usize> = BTreeMap::new();
    for (m, plan) in plans.iter().enumerate() {
        let mut doors: BTreeMap<String, (usize, Vec<usize>)> = BTreeMap::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for (i, exit) in elevation.door_exits.iter().enumerate() {
                let entry = doors.entry(exit.door.clone()).or_insert((e, Vec::new()));
                if entry.0 == e {
                    entry.1.push(i);
                }
            }
        }
        for (door, (e, exits)) in doors {
            let index = crate::names::next_stub_index(&mut next_stub, &plan.stem);
            stub_number = stub_number
                .checked_add(1)
                .ok_or_else(|| BuildError::Input("map numbers overflow".into()))?;
            stubs.push(Stub {
                owner: m,
                elevation: e,
                door,
                exits,
                stem: stub_stem(&plan.stem, index)?,
                number: stub_number,
            });
        }
    }
    {
        let mut all: BTreeMap<&str, &str> = BTreeMap::new();
        for plan in &plans {
            all.insert(&plan.stem, plan.input.map_name);
        }
        for stub in &stubs {
            let owner = plans[stub.owner].input.map_name;
            if let Some(other) = all.insert(&stub.stem, owner) {
                return Err(BuildError::Input(format!(
                    "the stub map {} of map {owner} collides with a map of {other}; rename one \
                     of them (stub stems are a map's first four letters)",
                    stub.stem
                )));
            }
        }
    }
    let stub_of = |m: usize, door: &str| {
        stubs
            .iter()
            .find(|s| s.owner == m && s.door == door)
            .map(|s| s.number)
    };

    // The maps' objects and files.
    let reach = crate::reach::planned_reach(&plans);
    let mut built_maps: Vec<BuiltMap> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        let mut report = BuildReport {
            interactive: plan.interactive,
            art_duplicates: duplicates[m],
            notes: plan.notes.clone(),
            first_map_number: first_number,
            ..BuildReport::default()
        };
        let placed_any = plan
            .elevations
            .iter()
            .any(|e| !e.spots.is_empty() || !e.hidden_spots.is_empty());
        if placed_any {
            report.notes.extend(packet_note.clone());
            report.critter_ai_packet = Some(critter_ai.0);
            report.critter_team = Some(critter_ai.1);
        }
        let mut next_id = match options.object_id_base {
            Some(base) => base.saturating_add((m as u32).saturating_mul(crate::OBJECT_ID_STRIDE)),
            None => 1u32,
        };
        let mut take_id = || {
            let id = next_id;
            next_id += 1;
            id
        };
        let mut counts = MapLoot {
            file: format!("maps/{}.map", plan.stem),
            ..MapLoot::default()
        };
        let mut per_objects: Vec<Vec<MapObject>> = Vec::new();
        let mut object_refs: Vec<ObjectRef> = Vec::new();
        let mut world_grids: Vec<(u8, i32)> = Vec::new();
        let mut hidden_objects: Vec<(String, u8, i32)> = Vec::new();
        let mut hidden_critters: Vec<HiddenCritter> = Vec::new();
        let mut placed_critters: Vec<(u8, PlacedCritter)> = Vec::new();
        let mut elevation_critters: Vec<Vec<PlacedCritter>> = Vec::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let level = e as u8;
            let mut objects: Vec<MapObject> = Vec::new();
            // The visible placements, then the hidden ones.
            for (placement, hidden) in elevation
                .placements
                .iter()
                .map(|p| (p, false))
                .chain(elevation.hidden_placements.iter().map(|p| (p, true)))
            {
                let fid = art_fid[m][e][placement.art];
                let first = objects.len();
                if let Some(loot) = loot.as_mut()
                    && placement.role == Role::Item
                    && loot.is_item(&placement.reference)
                {
                    let placed =
                        loot.objects(placement, None, fid, level, &mut take_id, &mut counts)?;
                    objects.extend(placed.unwrap_or_default());
                    note_objects(
                        &mut objects,
                        first,
                        placement,
                        level,
                        hidden,
                        !elevation.context_refs.contains(&placement.reference),
                        &mut object_refs,
                        &mut hidden_objects,
                    );
                    continue;
                }
                let blocking = effective_blocking(placement.role, placement.blocking);
                let extra = loot
                    .as_ref()
                    .and_then(|l| l.extra(&placement.reference, placement.role));
                let usable = usable(plan, e, placement);
                let sound = loot
                    .as_ref()
                    .map_or(0, |l| l.opening(&placement.reference, placement.role));
                let (pid, flags) = prototypes[m][&(
                    e,
                    placement.art,
                    placement.role,
                    blocking,
                    proto_extra(&plan.input.options, placement, extra.as_ref()),
                    usable,
                    like_doors(elevation, placement),
                    sound,
                )];
                if let Some(loot) = loot.as_mut() {
                    counts.named_placements +=
                        usize::from(extra.as_ref().is_some_and(|x| x.text.is_some()));
                    if let Some(placed) = loot.objects(
                        placement,
                        Some((pid, fid)),
                        fid,
                        level,
                        &mut take_id,
                        &mut counts,
                    )? {
                        objects.extend(placed);
                        note_objects(
                            &mut objects,
                            first,
                            placement,
                            level,
                            hidden,
                            !elevation.context_refs.contains(&placement.reference),
                            &mut object_refs,
                            &mut hidden_objects,
                        );
                        continue;
                    }
                }
                let mut object = plain_object(
                    take_id(),
                    pid,
                    art_fid[m][e][placement.art],
                    placement.hex,
                    level,
                    flags,
                );
                object.displacement = placement.displacement;
                object.state = ObjectState::Other {
                    word: 0,
                    detail: match placement.role {
                        Role::Door => ObjectDetail::Door(LockFlags(0)),
                        Role::Item => ObjectDetail::Charges(0),
                        _ => ObjectDetail::Plain,
                    },
                };
                objects.push(object);
                note_objects(
                    &mut objects,
                    first,
                    placement,
                    level,
                    hidden,
                    !elevation.context_refs.contains(&placement.reference),
                    &mut object_refs,
                    &mut hidden_objects,
                );
            }
            if let Some((wall, _, fid)) = &wall_blocker {
                for hex in &elevation.wall_hexes {
                    objects.push(plain_object(
                        take_id(),
                        wall.pid,
                        *fid,
                        *hex,
                        level,
                        wall.flags,
                    ));
                }
            }
            for hex in &elevation.border {
                objects.push(plain_object(
                    take_id(),
                    blocker.pid,
                    blocker_fid,
                    *hex,
                    level,
                    blocker.flags,
                ));
            }
            let mut placed_grids = BTreeSet::new();
            if let Some(exit_fid) = exit_fid {
                for exit in &elevation.door_exits {
                    let number = stub_of(m, &exit.door)
                        .ok_or_else(|| BuildError::Input("an exit without its stub".into()))?;
                    for hex in &exit.grid_hexes {
                        if placed_grids.insert(*hex) {
                            objects.push(exit_object(
                                take_id(),
                                exit_fid,
                                *hex,
                                level,
                                exit_flags,
                                number as i32,
                                STUB_ENTRY,
                                0,
                                0,
                            ));
                        }
                    }
                }
                for link in &elevation.links {
                    let (dm, de, to, facing) = link.to;
                    for hex in &link.grid {
                        if placed_grids.insert(*hex) {
                            objects.push(exit_object(
                                take_id(),
                                exit_fid,
                                *hex,
                                level,
                                exit_flags,
                                plans[dm].number as i32,
                                to,
                                de,
                                facing,
                            ));
                        }
                    }
                }
                // Town-map exits (crate::hub): map -1; the engine keeps
                // the chosen entrance's own hex, so the grid names this
                // map's entrance.
                for town in &elevation.town_exits {
                    for hex in &town.grid {
                        if placed_grids.insert(*hex) {
                            world_grids.push((level, *hex));
                            objects.push(exit_object(
                                take_id(),
                                exit_fid,
                                *hex,
                                level,
                                exit_flags,
                                crate::hub::TOWN_MAP,
                                plan.entrance_hex().unwrap_or(0),
                                plan.entrance_elevation as u8,
                                0,
                            ));
                        }
                    }
                }
                // SPEC-025 seamless cardinal border exit strips (`to_hex = 0`
                // aligned crossing sentinel) on elevation 0.
                if e == 0 {
                    for border in &plan.input.options.seamless_borders {
                        for hex in border.side.strip_hexes() {
                            if elevation.walkable[hex as usize] && placed_grids.insert(hex) {
                                objects.push(exit_object(
                                    take_id(),
                                    exit_fid,
                                    hex,
                                    level,
                                    exit_flags,
                                    border.to_map,
                                    0,
                                    border.to_elevation,
                                    0,
                                ));
                            }
                        }
                    }
                }
            }
            let mut here = Vec::new();
            for (spot, key) in elevation
                .spots
                .iter()
                .chain(elevation.hidden_spots.iter())
                .zip(&spot_keys[m][e])
            {
                let critter = &plan.input.critters[spot.index];
                let prototype = &critter_protos[key];
                let record = CritterRecord::from_prototype(
                    prototype,
                    take_id(),
                    spot.hex,
                    level,
                    spot.orientation,
                )
                .map_err(|e| BuildError::emit(format!("critter {}", critter.reference), e))?;
                let kitted = match loot.as_mut() {
                    Some(loot) => loot.critter_object(
                        &record,
                        critter,
                        &critter_files[&critter.art],
                        &mut take_id,
                        &mut counts,
                    )?,
                    _ => None,
                };
                let mut object = match kitted {
                    Some(object) => object,
                    None => critter_object(&record).map_err(|e| {
                        BuildError::emit(format!("critter {}", critter.reference), e)
                    })?,
                };
                if critter.hidden {
                    object.flags = BasicFlags(object.flags.0 | BasicFlags::HIDDEN.0);
                }
                if starts_knocked_out(&plan.input.options, critter)
                    && let ObjectState::Critter(state) = &mut object.state
                {
                    state.results.0 |= crate::KNOCKED_OUT;
                }
                if critter.dead {
                    let files = &critter_files[&critter.art];
                    let anim = critters::BODY_ART
                        .into_iter()
                        .find(|a| a.suffix_str(WeaponCode::Unarmed).is_ok_and(|s| files.contains_key(&s)))
                        .ok_or_else(|| {
                            BuildError::Input(format!(
                                "critter {} is a body and its sprite set has no lying picture (ra or rb)",
                                critter.reference
                            ))
                        })?;
                    emit::map::lay_down(&mut object, anim).map_err(|e| {
                        BuildError::emit(format!("critter {}", critter.reference), e)
                    })?;
                }
                object_refs.push(ObjectRef {
                    reference: critter.reference.clone(),
                    elevation: level,
                    id: object.id,
                    hex: spot.hex,
                    pid: object.pid,
                    hidden: critter.hidden,
                    closes: None,
                });
                objects.push(object);
                let placed = PlacedCritter {
                    reference: critter.reference.clone(),
                    index: spot.index,
                    hex: spot.hex,
                    orientation: spot.orientation,
                    steps: spot.steps,
                    moved: spot.moved,
                    pid: prototype.pid,
                    stem: set_art[&critter.art].0.clone(),
                };
                if critter.hidden {
                    hidden_critters.push(HiddenCritter {
                        elevation: level,
                        placed,
                        presence_of: critter.presence_of.clone(),
                    });
                    continue;
                }
                here.push(placed.clone());
                placed_critters.push((level, placed));
            }
            elevation_critters.push(here);
            per_objects.push(objects);
        }
        // The hexes of what closes a way, last: every other object keeps its
        // id. The reports below take the ways as open, as the plan did.
        let mut closed_objects: Vec<Vec<MapObject>> = Vec::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let mut objects = Vec::new();
            for (way, hex, n, closes) in crate::closers::numbered(&elevation.closed_ways) {
                let mut object = plain_object(
                    take_id(),
                    way_blockers[n].pid,
                    blocker_fid,
                    hex,
                    e as u8,
                    way_blockers[n].flags,
                );
                if way.open {
                    object.flags = BasicFlags(object.flags.0 | BasicFlags::HIDDEN.0);
                }
                object_refs.push(ObjectRef {
                    reference: way.reference.clone(),
                    elevation: e as u8,
                    id: object.id,
                    hex,
                    pid: object.pid,
                    hidden: way.open,
                    closes: Some(closes),
                });
                objects.push(object);
            }
            closed_objects.push(objects);
        }
        let total: usize = per_objects
            .iter()
            .chain(&closed_objects)
            .map(Vec::len)
            .sum();
        if total > MAX_OBJECTS {
            return Err(BuildError::Input(format!(
                "the map needs {total} objects; the format holds {MAX_OBJECTS}"
            )));
        }
        if let Some(loot) = loot.as_mut() {
            let records: usize = per_objects
                .iter()
                .map(|objects| crate::loot_build::inventory_records(objects))
                .sum();
            if total + records > MAX_OBJECTS {
                return Err(BuildError::Input(format!(
                    "map {}: {total} objects and {records} inventory records; the format reads \
                     at most {MAX_OBJECTS} records in all",
                    plan.input.map_name
                )));
            }
            counts.inventory_records = records;
            loot.report.maps.push(counts);
        }
        report.objects = total;
        placed_critters.sort_by_key(|(_, c)| c.index);
        report.critters = placed_critters.iter().map(|(_, c)| c.clone()).collect();
        hidden_critters.sort_by_key(|c| c.placed.index);
        report.hidden_critters = hidden_critters;
        report.hidden_objects = hidden_objects;
        let critter_elevations: Vec<u8> = placed_critters.iter().map(|(e, _)| *e).collect();
        let mut skipped_critters: Vec<_> = plan
            .elevations
            .iter()
            .flat_map(|e| e.skipped_critters.iter().cloned())
            .collect();
        skipped_critters.sort_by_key(|s| s.index);
        report.skipped_critters = skipped_critters;
        report.skipped_teleports = plan
            .elevations
            .iter()
            .flat_map(|e| e.skipped.iter().cloned())
            .collect();
        let entry = plan.entrance_hex().ok_or(BuildError::NoWalkableHex)?;
        let mut elevations = Vec::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let main_hex = if e == plan.entrance_elevation {
                Some(entry)
            } else {
                elevation.arrivals.first().map(|(hex, _)| *hex)
            };
            let components = component_report(
                &per_objects[e],
                &elevation.walkable,
                main_hex,
                &elevation.door_exits,
                &elevation_critters[e],
            );
            if components.leaked > 0 {
                report.notes.push(format!(
                    "{}{} hexes that are not walkable can be walked onto from walkable ones: the \
                     sealing border leaks",
                    if plan.elevations.len() > 1 && e > 0 {
                        format!("elevation {e}: ")
                    } else {
                        String::new()
                    },
                    components.leaked
                ));
            }
            if elevation.input.backdrop.is_some()
                && let Some(line) = door_components(
                    &per_objects[e],
                    &elevation.walkable,
                    main_hex,
                    &elevation_critters[e],
                    plan.input.critters,
                    &components,
                )
            {
                report.notes.push(format!(
                    "{}{line}",
                    if plan.elevations.len() > 1 && e > 0 {
                        format!("elevation {e}: ")
                    } else {
                        String::new()
                    }
                ));
            }
            if elevation.moved_off_links > 0 {
                report.notes.push(format!(
                    "{}moved off link hexes: {}",
                    if plan.elevations.len() > 1 && e > 0 {
                        format!("elevation {e}: ")
                    } else {
                        String::new()
                    },
                    elevation.moved_off_links
                ));
            }
            let readability = crate::readability::measure(
                &elevation.verdicts,
                &elevation.walkable,
                &elevation.placement_blocks,
                &elevation.cover,
                elevation.options.entrance_box,
                elevation.options.readability_sight,
            );
            let blocked = islands::engine_blocked(&per_objects[e]);
            let comps = islands::components(|h| !blocked[h as usize])
                .retain_holding(|h| elevation.walkable[h as usize]);
            elevations.push(ElevationReport {
                elevation: e as u8,
                band: elevation.options.interior.as_ref().map(|i| i.band()),
                walk: elevation.stats.clone(),
                entrance: elevation.entrance,
                components,
                passages: elevation.passages.clone(),
                islands_left: elevation.islands_left.clone(),
                opened_hexes: elevation.opened.len(),
                blockers: elevation.border.len(),
                objects: per_objects[e].len(),
                readability,
                arrivals: elevation
                    .arrivals
                    .iter()
                    .map(|(hex, what)| (what.clone(), *hex, comps.of(*hex)))
                    .collect(),
                critters: elevation_critters[e]
                    .iter()
                    .map(|c| c.reference.clone())
                    .collect(),
                islands: {
                    let mut islands = diagnoses[m][e].clone();
                    if let Some(r) = &reach {
                        for island in &mut islands {
                            island.reached = Some(r[m][e][island.first_hex as usize]);
                        }
                    }
                    islands
                },
                reached: reach.as_ref().map(|r| {
                    (
                        (0..HEXES)
                            .filter(|h| elevation.walkable[*h] && r[m][e][*h])
                            .count(),
                        elevation.walkable.iter().filter(|w| **w).count(),
                    )
                }),
                closed: elevation.closed.clone(),
                perches: elevation.perches.clone(),
                lost_to_closing: elevation.placed_before_closing.as_ref().map(|placed| {
                    let mut lost: Vec<String> = placed
                        .iter()
                        .filter(|i| elevation.spots.iter().all(|s| s.index != **i))
                        .map(|i| {
                            let c = &plan.input.critters[*i];
                            if c.name.is_empty() {
                                c.reference.clone()
                            } else {
                                c.name.clone()
                            }
                        })
                        .collect();
                    lost.sort();
                    lost
                }),
                moved_off_links: elevation.moved_off_links,
                places_off_cuts: elevation.places_off_cuts,
            });
        }
        // Furniture: the footprints used, and upright art walkers can stand
        // inside.
        let footprints = &plan.input.options.footprints;
        let mut furniture = FurnitureReport {
            footprints_given: footprints.len(),
            ..FurnitureReport::default()
        };
        let mut used: BTreeSet<&str> = BTreeSet::new();
        let mut empty: BTreeSet<&str> = BTreeSet::new();
        for (e, elevation) in plan.elevations.iter().enumerate() {
            used.extend(elevation.footprints.used.iter().map(String::as_str));
            empty.extend(elevation.footprints.empty.iter().map(String::as_str));
            furniture.blocked_hexes += elevation.footprint_blocked;
            furniture.suspects.extend(crate::furniture::suspects(
                e as u8,
                elevation.input.art,
                &elevation.placements,
                &elevation.walkable,
                &elevation.cover,
                footprints,
            ));
        }
        furniture.footprints_used = used.len();
        furniture.empty_footprints = empty.into_iter().map(str::to_owned).collect();
        let main = &elevations[plan.entrance_elevation];
        report.entrance = main.entrance.unwrap_or_default();
        report.entry_hex = entry;
        report.walk = main.walk.clone();
        report.components = main.components.clone();
        report.passages = main.passages.clone();
        report.islands_left = main.islands_left.clone();
        report.reach = main.reached;
        report.closed = main.closed.clone();
        report.perches = main.perches.clone();
        report.lost_to_closing = main.lost_to_closing.clone();
        report.opened_hexes = main.opened_hexes;
        report.blockers = main.blockers;
        report.readability = main.readability;

        // The map file.
        let map_file = format!("{}.map", plan.stem);
        let mut map = empty_map(&header_name(&plan.stem)?, plan.number as i32, entry)
            .map_err(|e| BuildError::emit(map_file.clone(), e))?;
        map.header.entry_elevation = plan.entrance_elevation as u8;
        let mut under_squares = 0;
        for (e, elevation) in plan.elevations.iter().enumerate() {
            let blank = elevation.blank_squares.as_deref();
            let under = elevation
                .input
                .backdrop
                .as_ref()
                .and_then(|b| b.under_floor.as_ref())
                .zip(under_index[m][e].as_ref());
            map.tiles[e] = Some(
                elevation
                    .input
                    .ground
                    .squares
                    .iter()
                    .enumerate()
                    .map(|(square, library)| {
                        if blank.is_some_and(|b| b[square]) {
                            return tile_word(BLANK_TILE);
                        }
                        if let Some((under, (index, _))) = under {
                            // A painted elevation's floor: its under-floor
                            // tile, else blank.
                            return match under.tile_of(under.squares[square]) {
                                Some(tile) => {
                                    under_squares += 1;
                                    tile_word(index[tile])
                                }
                                None => tile_word(BLANK_TILE),
                            };
                        }
                        tile_word(floor_of(&tile_index[m][e], *library))
                    })
                    .collect(),
            );
        }
        map.objects.total = total;
        for (e, closed) in closed_objects.into_iter().enumerate() {
            for way in &plan.elevations[e].closed_ways {
                let hexes: Vec<String> = way.hexes.iter().map(|h| h.hex.to_string()).collect();
                report.notes.push(format!(
                    "closes a way: {} on elevation {e}, {} at the start: hexes {}",
                    way.reference,
                    if way.open { "open" } else { "closed" },
                    hexes.join(", ")
                ));
                if way.played {
                    report.notes.push(format!(
                        "a gate only a script plays: {} on elevation {e}: PlayGroup Forward is \
                         taken to open it, by the word; its mesh must rest shut (contracts 14.82)",
                        way.reference
                    ));
                }
            }
            per_objects[e].extend(closed);
        }
        for (e, objects) in per_objects.into_iter().enumerate() {
            map.objects.elevations[e] = objects;
        }
        builder.add_map(
            &map_file,
            &map,
            plan.number,
            plan.entrance_elevation as u8,
            entry,
        )?;
        report.map_file = format!("maps/{map_file}");
        report.map_number = plan.number;
        let mut backdrop = None;
        if let Some((wall, file, fid)) = &wall_blocker
            && plan.elevations.iter().any(|e| e.input.backdrop.is_some())
        {
            backdrop = Some(crate::BackdropReport {
                blocker_pid: wall.pid,
                blocker_file: file.clone(),
                art_fid: fid.0,
                art_entry: usize::from(fid.base()),
                blockers: plan.elevations.iter().map(|e| e.wall_hexes.len()).collect(),
                skipped_on_doors: plan.elevations.iter().map(|e| e.walls_on_doors).sum(),
                skipped_on_objects: plan.elevations.iter().map(|e| e.walls_on_objects).sum(),
                opened_for_approach: plan.elevations.iter().map(|e| e.opened_for_approach).sum(),
                unreachable: unreachable_after_links(plan, reach.as_ref().map(|r| &r[m][..])),
                moved_for_reach: plan
                    .elevations
                    .iter()
                    .enumerate()
                    .flat_map(|(e, el)| {
                        el.moved_for_reach.iter().map(move |(r, from, to)| {
                            format!("{r} on elevation {e} hex {from} to {to}")
                        })
                    })
                    .collect(),
                reached_elsewhere: plan
                    .elevations
                    .iter()
                    .enumerate()
                    .flat_map(|(e, el)| {
                        el.reached_elsewhere
                            .iter()
                            .map(move |(r, h)| format!("{r} on elevation {e} hex {h}"))
                    })
                    .collect(),
                elevations: plan
                    .elevations
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.input.backdrop.is_some())
                    .map(|(e, _)| e as u8)
                    .collect(),
                tiles_not_written: plan
                    .elevations
                    .iter()
                    .filter(|e| e.input.backdrop.is_some())
                    .map(|e| e.input.ground.tiles.len())
                    .sum(),
                under_floor_tiles: under_index[m]
                    .iter()
                    .flatten()
                    .flat_map(|(index, _)| index.iter().copied())
                    .filter(|entry| *entry != BLANK_TILE)
                    .collect::<BTreeSet<u16>>()
                    .len(),
                under_floor_new: under_index[m].iter().flatten().map(|(_, new)| new).sum(),
                under_floor_squares: under_squares,
                under_floor_cap: under_cap_report.clone(),
            });
        }
        let district = plan
            .district
            .as_ref()
            .map(|d| district_report(&plans, m, d));
        let hub = plan
            .input
            .options
            .hub
            .as_ref()
            .map(|h| hub_built(plan, m, h, &object_refs));
        if let Some(h) = &plan.input.options.hub {
            builder.set_lookup(&map_file, &h.label);
        }
        let mut places_off_cuts = crate::PlaceCutCounts::default();
        for elevation in &plan.elevations {
            places_off_cuts.add(elevation.places_off_cuts);
        }
        built_maps.push(BuiltMap {
            file: format!("maps/{map_file}"),
            number: plan.number,
            entrance_elevation: plan.entrance_elevation as u8,
            walkable: plan.elevations.iter().map(|e| e.walkable.clone()).collect(),
            world_grids,
            elevations,
            links: Vec::new(),
            critter_elevations,
            objects: object_refs,
            report,
            furniture,
            district,
            backdrop,
            routes: plan.routes.clone(),
            hub,
            cut_off: plan.cut_off.clone(),
            places_off_cuts,
        });
    }

    // Stub maps.
    for stub in &stubs {
        let plan = &plans[stub.owner];
        let elevation = &plan.elevations[stub.elevation];
        let first: &DoorExit = &elevation.door_exits[stub.exits[0]];
        let exit_fid =
            exit_fid.ok_or_else(|| BuildError::Input("an exit without exit-grid art".into()))?;
        let floor = Frame::square_of_hex(first.door_hex)
            .and_then(|square| elevation.input.ground.squares.get(square as usize))
            .map_or(1, |library| {
                floor_of(&tile_index[stub.owner][stub.elevation], *library)
            });
        let mut tiles = vec![TilePair::BLANK; 10_000];
        for hex in crate::exits::hexes_around(STUB_ENTRY, STUB_FLOOR_RADIUS, false) {
            if let Some(square) = Frame::square_of_hex(hex) {
                tiles[square as usize] = tile_word(floor);
            }
        }
        let mut objects = Vec::new();
        for (id, hex) in crate::exits::hexes_around(STUB_ENTRY, STUB_EXIT_RADIUS, true)
            .into_iter()
            .enumerate()
        {
            objects.push(exit_object(
                id as u32 + 1,
                exit_fid,
                hex,
                0,
                exit_flags,
                plan.number as i32,
                first.return_hex,
                stub.elevation as u8,
                first.return_orientation,
            ));
        }
        let file = format!("{}.map", stub.stem);
        let mut map = empty_map(&header_name(&stub.stem)?, stub.number as i32, STUB_ENTRY)
            .map_err(|e| BuildError::emit(file.clone(), e))?;
        map.tiles[0] = Some(tiles);
        map.objects.total = objects.len();
        map.objects.elevations[0] = objects;
        builder.add_map(&file, &map, stub.number, 0, STUB_ENTRY)?;
        let report = &mut built_maps[stub.owner].report;
        for index in &stub.exits {
            let exit = &elevation.door_exits[*index];
            report.exits.push(ExitReport {
                door: exit.door.clone(),
                door_hex: exit.door_hex,
                interior: exit.interior.clone(),
                interior_editor_id: exit.interior_editor_id.clone(),
                stub_file: file.clone(),
                stub_number: stub.number,
                grid_hexes: exit.grid_hexes.clone(),
                grid_steps: exit.grid_steps,
                return_hex: exit.return_hex,
                return_orientation: exit.return_orientation,
                return_from_teleport: exit.return_from_teleport,
            });
        }
    }
    for map in &mut built_maps {
        map.report
            .exits
            .sort_by(|a, b| a.door.cmp(&b.door).then(a.door_hex.cmp(&b.door_hex)));
    }

    // Links, with whether each has a return.
    let mut expected_one_way: BTreeSet<String> = BTreeSet::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for link in &elevation.links {
                let (dm, de, to, facing) = link.to;
                let returns = plans[dm].elevations[usize::from(de)]
                    .links
                    .iter()
                    .any(|back| back.to.0 == m && usize::from(back.to.1) == e);
                let why_one_way = (!returns).then(|| one_way_reason(&plans, &references, e, link));
                if !returns {
                    expected_one_way.insert(crate::verify::pair_label(
                        &format!("{}.map", plan.stem),
                        e as u8,
                        &format!("{}.map", plans[dm].stem),
                        de,
                    ));
                    built_maps[m].report.notes.push(format!(
                        "{} {} leads to {} elevation {de}, but nothing there leads back: {}",
                        match link.kind {
                            crate::LinkKind::Door => "door",
                            crate::LinkKind::Stairs => "stairs",
                            crate::LinkKind::Seam => "seam",
                        },
                        link.from,
                        plans[dm].stem,
                        why_one_way.as_deref().unwrap_or("")
                    ));
                }
                if let Some(note) = shut_behind(&plans, elevation, link) {
                    built_maps[m].report.notes.push(note);
                }
                built_maps[m].links.push(LinkReport {
                    kind: link.kind,
                    from: link.from.clone(),
                    elevation: e as u8,
                    door_hex: link.door_hex,
                    grid_hexes: link.grid.clone(),
                    grid_steps: link.steps,
                    to_file: format!("maps/{}.map", plans[dm].stem),
                    to_number: plans[dm].number,
                    to_elevation: de,
                    to_hex: to,
                    to_orientation: facing,
                    returns,
                    why_one_way,
                });
            }
        }
    }

    // Registration, and the map table Fallout 2 transitions read.
    let (maps_txt, maps_note) = builder.register_maps()?;
    let maps = builder.maps();
    builder.lists.finish(&mut builder.layer)?;
    if plans
        .iter()
        .any(|p| !p.input.options.seamless_borders.is_empty())
    {
        let mut toml = builder
            .layer
            .manifest_text()
            .map_err(|e| BuildError::emit("vault-mod.toml", e))?;
        for plan in &plans {
            for border in &plan.input.options.seamless_borders {
                toml.push_str(&format!(
                    "\n[[seamless_edges]]\nfrom_map = {}\nfrom_elevation = 0\nside = \"{}\"\nto_map = {}\nto_elevation = {}\n",
                    plan.number,
                    border.side.as_str(),
                    border.to_map,
                    border.to_elevation
                ));
            }
        }
        let manifest = vault_formats::mod_manifest::ModManifest::parse(&toml).map_err(|e| {
            BuildError::emit("vault-mod.toml", emit::EmitError::Manifest(e.to_string()))
        })?;
        let mut updated = emit::ModLayer::from_manifest(manifest)
            .map_err(|e| BuildError::emit("vault-mod.toml", e))?;
        if let Some((area, world)) = builder.layer.hub() {
            updated.set_hub(area, world);
        }
        for (path, bytes) in builder.layer.files() {
            updated
                .insert(path, bytes.clone())
                .map_err(|e| BuildError::emit(path, e))?;
        }
        builder.layer = updated;
    }
    let mut prototype_counts: BTreeMap<String, usize> = BTreeMap::new();
    for category in &builder.lists.touched_protos {
        let base = input
            .base_files
            .get(&proto::prototype_list_path(*category))
            .map_or(Ok(0), |bytes| {
                ProtoList::from_base(*category, bytes).map(|l| l.len())
            })
            .map_err(|e| base_error(&proto::prototype_list_path(*category), e))?;
        prototype_counts.insert(
            category.directory().into(),
            builder.lists.protos[category].len() - base,
        );
    }

    let verify = crate::verify_layer(&builder.layer, input.base_files)?;
    if options.isolated {
        let wanted = input.maps.len();
        let grids: usize = verify.maps.iter().map(|map| map.exit_grids).sum();
        if verify.maps.len() != wanted || grids > 0 {
            let file = built_maps[0].report.map_file.clone();
            return Err(BuildError::verify(
                file,
                if single {
                    format!(
                        "an interior demo is one map without exit grids; the layer holds {} \
                         maps and {grids} exit grids",
                        verify.maps.len()
                    )
                } else {
                    format!(
                        "an isolated layer holds its {wanted} maps and no exit grid; it holds {} \
                         maps and {grids} exit grids",
                        verify.maps.len()
                    )
                },
            ));
        }
    }
    let links = crate::verify_links(&builder.layer, input.base_files)?;
    crate::verify_clearance(&builder.layer, input.base_files, &built_maps)?;
    if let Some(loot) = loot.as_mut() {
        let check = crate::verify_loot(&builder.layer, input.base_files)?;
        if let Some(item) = loot
            .report
            .items
            .iter()
            .find(|item| check.no_inventory_art.contains(&item.pid))
        {
            return Err(BuildError::verify(
                item.file.clone(),
                format!("item {} has no inventory art", item.key),
            ));
        }
        loot.report.skipped.sort();
        loot.report.check = check;
    }
    let found: BTreeSet<String> = links.one_way.iter().cloned().collect();
    if found != expected_one_way {
        // Every difference, each naming the map whose exit grids differ
        // from its plan: the destination of the link (`map <stem>: ...`).
        let culprit = |pair: &str| -> String {
            pair.split(" -> ")
                .nth(1)
                .and_then(|to| to.split(".map").next())
                .unwrap_or("")
                .to_owned()
        };
        let mut lines: Vec<String> = Vec::new();
        for pair in found.difference(&expected_one_way) {
            lines.push(format!(
                "map {}: {pair} is one way as written, planned with a way back",
                culprit(pair)
            ));
        }
        for pair in expected_one_way.difference(&found) {
            lines.push(format!(
                "map {}: {pair} was planned one way, written with a way back",
                culprit(pair)
            ));
        }
        return Err(BuildError::verify(
            "links",
            format!("one-way links differ from the plan: {}", lines.join("; ")),
        ));
    }

    // Layer-wide fields, and each interior map's own account.
    for (m, built) in built_maps.iter_mut().enumerate() {
        let plan = &plans[m];
        let report = &mut built.report;
        report.maps = maps.clone();
        report.maps_txt = maps_txt;
        report.notes.extend(maps_note.clone());
        report.art_entries = art_entries.clone();
        report.art_lists = art_lists.clone();
        report.prototypes = prototype_counts.clone();
        report.critter_sets = critter_sets.clone();
        report.critter_prototypes = critter_prototypes.clone();
        report.verify = verify.clone();
        let Some(interior) = &plan.elevations[plan.entrance_elevation].options.interior else {
            continue;
        };
        let (near, given) = plan.entrance_near.unwrap_or((plan.window_centre, false));
        let mut account = InteriorReport {
            cells: plan
                .input
                .cells
                .iter()
                .filter(|cell| cell.is_interior())
                .map(|cell| (cell.form.to_string(), cell.editor_id.clone()))
                .collect(),
            floor_z: interior.floor_z,
            band: interior.band(),
            entrance_near: [near[0] as f32, near[1] as f32],
            entrance_near_given: given,
            doors: plan.listed_doors.clone(),
            ..InteriorReport::default()
        };
        let other = |index: usize| match plan.levels.get(index) {
            Some(CritterLevel::Other(z)) => Some(*z),
            _ => None,
        };
        for critter in &report.critters {
            if let Some(z) = other(critter.index) {
                account.clamped.push((critter.reference.clone(), z));
            }
        }
        account.other_level = report
            .skipped_critters
            .iter()
            .filter(|skipped| {
                other(skipped.index).is_some() && skipped.reason.starts_with("on another level")
            })
            .cloned()
            .collect();
        account.unknown_level = plan
            .input
            .critters
            .iter()
            .zip(&plan.levels)
            .filter(|(_, level)| matches!(level, CritterLevel::Unknown))
            .map(|(critter, _)| critter.reference.clone())
            .collect();
        if !account.unknown_level.is_empty() {
            report.notes.push(format!(
                "{} critters name references the interior cells do not hold; their level is \
                 unknown and they were placed as on the floor level",
                account.unknown_level.len()
            ));
        }
        report.interior = Some(account);
    }
    let stub_list = stubs
        .iter()
        .map(|s| (format!("{}.map", s.stem), s.number))
        .collect();
    Ok(BuiltLayer {
        layer: builder.layer,
        maps: built_maps,
        stubs: stub_list,
        verify,
        links,
        loot: loot.map(|l| l.report),
        moulds,
        chests,
    })
}

/// The note of a door that is there while its partner is hidden at the start
/// (contracts 14.140): he who goes through finds no door behind him. Whether
/// another way out stands open there says the note too.
fn shut_behind(
    plans: &[plan::MapPlan],
    own: &plan::ElevationPlan,
    link: &plan::PlannedLink,
) -> Option<String> {
    let (dm, de, to, _) = link.to;
    let there = &plans[dm].elevations[usize::from(de)];
    let partner = there
        .links
        .iter()
        .find(|back| back.door_hex.is_some() && own.is_partner(&link.from, &back.from))?;
    if own.starts_hidden(&link.from) || !there.starts_hidden(&partner.from) {
        return None;
    }
    let mut reached = BTreeSet::from([to]);
    let mut next = vec![to];
    while let Some(hex) = next.pop() {
        for beside in crate::walk::neighbours(hex) {
            if there.walkable[beside as usize] && reached.insert(beside) {
                next.push(beside);
            }
        }
    }
    let links = there.links.iter();
    let open = links
        .filter(|l| !there.starts_hidden(&l.from))
        .map(|l| &l.grid)
        .chain(there.town_exits.iter().map(|t| &t.grid))
        .chain(there.door_exits.iter().map(|x| &x.grid_hexes))
        .any(|grid| grid.iter().any(|hex| reached.contains(hex)));
    Some(format!(
        "door {} leads to {} elevation {de}, whose door back, {}, is hidden at the start; {}",
        link.from,
        plans[dm].stem,
        partner.from,
        if open {
            "another way out is open there"
        } else {
            "NO OTHER WAY OUT is open there"
        }
    ))
}

/// Why link `link` of an elevation `e` has no way back (its destination
/// elevation holds no link to it): what became of the door's partner, read
/// from the plans and the cells' references.
fn one_way_reason(
    plans: &[plan::MapPlan],
    references: &BTreeMap<String, mir::Reference>,
    e: usize,
    link: &plan::PlannedLink,
) -> String {
    let (dm, _, _, _) = link.to;
    let to = &plans[dm].stem;
    if link.kind != crate::LinkKind::Door {
        return "a stair or seam end whose other end leads elsewhere".to_owned();
    }
    let Some(teleport) = references.get(&link.from).and_then(|r| r.teleport.as_ref()) else {
        return "the door's teleport is not in the cells".to_owned();
    };
    let partner = teleport.door.to_string();
    let Some(twin) = references.get(&partner) else {
        return format!("its partner door {partner} is in no cell the layer builds");
    };
    let back = twin.teleport.as_ref().map(|t| t.door.to_string());
    if back.as_deref() != Some(link.from.as_str()) {
        return format!(
            "its partner door {partner} leads {} in the source: a one-way door",
            match &back {
                Some(other) => format!("to {other}, not back"),
                None => "nowhere".to_owned(),
            }
        );
    }
    let placed: Vec<usize> = plans[dm]
        .elevations
        .iter()
        .enumerate()
        .filter(|(_, el)| el.placements.iter().any(|p| p.reference == partner))
        .map(|(g, _)| g)
        .collect();
    if let Some(g) = plans[dm]
        .elevations
        .iter()
        .position(|el| el.hidden_placements.iter().any(|p| p.reference == partner))
    {
        return format!(
            "its partner door {partner} stands hidden on elevation {g} of {to}: the source \
             starts it disabled (an enable group or a quest opens the way back later)"
        );
    }
    let Some(&g) = placed.first() else {
        return format!(
            "its partner door {partner} stands on no elevation of {to} (its storey or level is \
             not built, or the slicer left it off)"
        );
    };
    let el = &plans[dm].elevations[g];
    if let Some(back) = el.links.iter().find(|l| l.from == partner) {
        let (bm, be, _, _) = back.to;
        return format!(
            "its partner door {partner} on elevation {g} leads to {} elevation {be}, not \
             elevation {e}",
            plans[bm].stem
        );
    }
    if let Some(skip) = el.skipped.iter().find(|s| s.door == partner) {
        return format!(
            "its partner door {partner} on elevation {g} was skipped: {}",
            skip.reason
        );
    }
    if el.door_exits.iter().any(|x| x.door == partner) {
        return format!("its partner door {partner} on elevation {g} leads to a stub map");
    }
    if el.town_exits.iter().any(|x| x.from == partner) {
        return format!("its partner door {partner} on elevation {g} leads to the world map");
    }
    format!("its partner door {partner} on elevation {g} has no exit grid")
}

/// What a hub map's build made of its [`crate::hub::HubMapBuild`].
fn hub_built(
    plan: &plan::MapPlan,
    index: usize,
    hub: &crate::hub::HubMapBuild,
    objects: &[ObjectRef],
) -> crate::hub::HubBuilt {
    use crate::hub::{ContentReach, HubBuilt, TownExitReport};
    let e = plan.entrance_elevation;
    let entrance = plan.entrance_hex().map(|hex| {
        let facing = hub
            .entrance_toward
            .and_then(|p| plan.frame.hex_of_source(f64::from(p[0]), f64::from(p[1])))
            .filter(|t| *t != hex)
            .map_or(0, |t| crate::exits::orientation_towards(hex, t));
        (e as u8, hex, facing)
    });
    let mut town_exits = Vec::new();
    let mut notes = Vec::new();
    for (k, elevation) in plan.elevations.iter().enumerate() {
        for t in &elevation.town_exits {
            let leads_to = match t.kind {
                crate::hub::TownExitKind::Crossing => hub
                    .patches
                    .iter()
                    .find(|p| p.label == t.from)
                    .map(|p| p.leads_to.clone())
                    .unwrap_or_default(),
                _ => hub.door_leads.get(&t.from).cloned().unwrap_or_default(),
            };
            town_exits.push(TownExitReport {
                kind: t.kind,
                from: t.from.clone(),
                elevation: k as u8,
                door_hex: t.door_hex,
                grid_hexes: t.grid.clone(),
                leads_to,
            });
        }
        for s in &elevation.skipped {
            if s.reason.contains("town-map exit") {
                notes.push(format!("{}: {}", s.door, s.reason));
            }
        }
    }
    notes.extend(
        plan.notes
            .iter()
            .filter(|n| n.starts_with(crate::links::ARRIVAL_PROBLEM))
            .cloned(),
    );
    for p in &hub.portals {
        if !objects.iter().any(|o| o.reference == p.reference) {
            notes.push(format!(
                "way out {}: no object on this map (its exit grids stand at its source position)",
                p.reference
            ));
        }
    }
    // From the entrance, through the links that land on the same map and
    // elevation (a ladder up to a perch) as a walker takes them.
    let reach: Vec<Vec<bool>> = plan
        .elevations
        .iter()
        .enumerate()
        .map(|(k, elevation)| match entrance {
            Some((_, hex, _)) if k == e => {
                let grids = elevation.grid_hexes();
                let mut reached = crate::hub::walk_reach(&elevation.walkable, &grids, hex);
                let mut seeded: BTreeSet<i32> = BTreeSet::from([hex]);
                loop {
                    let next: Vec<i32> = elevation
                        .links
                        .iter()
                        .filter(|l| l.to.0 == index && usize::from(l.to.1) == k)
                        .filter(|l| l.grid.iter().any(|g| reached[*g as usize]))
                        .map(|l| l.to.2)
                        .filter(|h| !seeded.contains(h))
                        .collect();
                    if next.is_empty() {
                        break;
                    }
                    for h in next {
                        seeded.insert(h);
                        let more = crate::hub::walk_reach(&elevation.walkable, &grids, h);
                        for (r, m) in reached.iter_mut().zip(more) {
                            *r |= m;
                        }
                    }
                }
                reached
            }
            _ => vec![false; crate::walk::HEXES],
        })
        .collect();
    let content = hub
        .content
        .iter()
        .map(|reference| {
            let at = objects
                .iter()
                .find(|o| o.reference == *reference)
                .map(|o| (o.elevation, o.hex));
            let reached = at.is_some_and(|(k, hex)| {
                reach.get(usize::from(k)).is_some_and(|r| {
                    std::iter::once(hex)
                        .chain(crate::walk::neighbours(hex))
                        .any(|h| r.get(h as usize).copied().unwrap_or(false))
                })
            });
            ContentReach {
                reference: reference.clone(),
                at,
                reached,
            }
        })
        .collect();
    HubBuilt {
        hub: hub.hub.clone(),
        label: hub.label.clone(),
        pocket: hub.pocket.as_ref().map(|p| p.level),
        town_exits,
        entrance,
        notes,
        dropped: plan.hub_dropped.clone(),
        content,
    }
}

/// Target B: the interactive references the approach pass left without a
/// walkable neighbour in their elevation's largest walkable component
/// ([`plan::open_approaches`]), less those with a neighbour the layer's
/// start reaches through its links (`reach`, by elevation and hex: a deck
/// joined by stairs, not by ground) and those reached so on another
/// elevation: `<reference> on elevation <e> hex <h>`.
fn unreachable_after_links(plan: &plan::MapPlan, reach: Option<&[Vec<bool>]>) -> Vec<String> {
    let reached = |e: usize, hex: i32| {
        reach.is_some_and(|r| {
            r.get(e)
                .is_some_and(|r| crate::walk::neighbours(hex).any(|n| r[n as usize]))
        })
    };
    let mut fine: BTreeSet<&str> = BTreeSet::new();
    for (e, elevation) in plan.elevations.iter().enumerate() {
        for (reference, hex) in &elevation.unreachable {
            if reached(e, *hex) {
                fine.insert(reference);
            }
        }
    }
    let mut out = Vec::new();
    for (e, elevation) in plan.elevations.iter().enumerate() {
        for (reference, hex) in &elevation.unreachable {
            if !fine.contains(reference.as_str()) {
                out.push(format!("{reference} on elevation {e} hex {hex}"));
            }
        }
    }
    out
}
