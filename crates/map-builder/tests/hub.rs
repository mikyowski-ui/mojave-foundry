//! Town-map hubs (`map_builder::hub`) on a synthetic walled town of two
//! levels: a crater floor (level 0) with the gate out of the town and two
//! doors, a ring catwalk 300 units over it (level 1) with two doors, a
//! named guard and a quest object, a ramp between them; two interiors, a
//! shop entered from the floor and a saloon with a door on each level. A
//! third level the facts name holds nothing and is not built.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use common::scenes::full_base;
use common::*;
use map_builder::districts::WalkSamples;
use map_builder::hub::{
    ContentKind, DoorFate, HubContent, HubCrossing, HubDoor, HubInput, HubInterior,
    HubInteriorDoor, HubLevel, HubPlan, LABEL_PIXELS, TOWN_MAP, TownExitKind, plan_hub,
};
use map_builder::levels::{LevelOptions, LevelSplit, split_levels};
use map_builder::walk::{self, Frame};
use map_builder::{
    ArtCategory, BuildOptions, BuiltLayer, CritterPlacement, ElevationInput, InteriorBuild,
    LayerInput, LayerOptions, MapInput, Placement, Role, build_layer,
};
use mir::{CellDoc, CellLocation, FormKey, GroundSampler, NavTriangleDoc, NavmeshDoc, Reference};
use vault_formats::fallout2::Diagnostics;
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::{ByteSource, GameProfile, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Vfs};

const FLOOR_Z: f32 = 100.0;
const DECK_Z: f32 = 400.0;
const INSIDE_Z: f32 = 1000.0;
const TOWN_CELL: u32 = 0x1088;
const GATE: u32 = 0xd100;
const RING_SALOON: u32 = 0xd101;
const RING_STUB: u32 = 0xd102;
const FLOOR_SHOP: u32 = 0xd103;
const FLOOR_SALOON: u32 = 0xd104;
const SHOP: u32 = 0xa000;
const SHOP_DOOR: u32 = 0xa101;
const SALOON: u32 = 0xb000;
const SALOON_UP: u32 = 0xb101;
const SALOON_DOWN: u32 = 0xb102;
const WALKER: u32 = 0xc001;
const GUARD: u32 = 0xc002;
const PIPE: u32 = 0xc003;
const KEEPER: u32 = 0xa201;

fn key(form: u32) -> String {
    FormKey::new(PLUGIN, form).to_string()
}

fn measure(s: &str) -> u32 {
    7 * s.chars().count() as u32
}

fn navmesh3(form: u32, triangles: &[[[f32; 3]; 3]]) -> NavmeshDoc {
    let mut vertices = Vec::new();
    let mut docs = Vec::new();
    for t in triangles {
        let base = vertices.len() as u32;
        vertices.extend_from_slice(t);
        docs.push(NavTriangleDoc {
            vertices: [base, base + 1, base + 2],
            links: [-1; 3],
            flags: 0,
        });
    }
    NavmeshDoc {
        form: FormKey::new(PLUGIN, form),
        vertices,
        triangles: docs,
        cover_triangles: Vec::new(),
        door_links: Vec::new(),
        external_links: Vec::new(),
    }
}

fn quad(x0: f32, x1: f32, y0: f32, y1: f32, z: impl Fn(f32, f32) -> f32) -> Vec<[[f32; 3]; 3]> {
    let p = |x: f32, y: f32| [x, y, z(x, y)];
    vec![
        [p(x0, y0), p(x1, y0), p(x1, y1)],
        [p(x0, y0), p(x1, y1), p(x0, y1)],
    ]
}

const XS: [f32; 8] = [
    1200.0, 1300.0, 1600.0, 1900.0, 2100.0, 2400.0, 2700.0, 2800.0,
];
const YS: [f32; 7] = [1200.0, 1300.0, 1600.0, 1900.0, 2200.0, 2500.0, 2600.0];

fn town_navmesh() -> Vec<NavmeshDoc> {
    let (mut floor, mut ring, mut ramp) = (Vec::new(), Vec::new(), Vec::new());
    for xi in 0..XS.len() - 1 {
        for yi in 0..YS.len() - 1 {
            let (x0, x1, y0, y1) = (XS[xi], XS[xi + 1], YS[yi], YS[yi + 1]);
            if x0 == 1900.0 && y0 == 1600.0 {
                ramp.extend(quad(x0, x1, y0, y1, |_, y| {
                    DECK_Z - (y - 1600.0) / 300.0 * (DECK_Z - FLOOR_Z)
                }));
                continue;
            }
            floor.extend(quad(x0, x1, y0, y1, |_, _| FLOOR_Z));
            let inside = x0 >= 1300.0 && x1 <= 2700.0 && y0 >= 1300.0 && y1 <= 2500.0;
            let hole = x0 >= 1600.0 && x1 <= 2400.0 && y0 >= 1600.0 && y1 <= 2200.0;
            if inside && !hole {
                ring.extend(quad(x0, x1, y0, y1, |_, _| DECK_Z));
            }
        }
    }
    vec![
        navmesh3(0x7000, &floor),
        navmesh3(0x7001, &ring),
        navmesh3(0x7002, &ramp),
    ]
}

fn thing(form: u32, position: [f32; 3], kind: &str) -> Reference {
    let mut r = teleport_door(form, position, 0, 0, None, None);
    r.teleport = None;
    r.base_kind = Some(kind.into());
    r.kind = if kind == "NPC_" {
        mir::RefKind::Npc
    } else {
        mir::RefKind::Object
    };
    r
}

/// A teleport door into an interior cell (`Some(name)`) or an exterior
/// cell (`None`: the town's own cell, or `outside` for another
/// worldspace), arriving at `arrival`.
fn door(
    form: u32,
    at: [f32; 3],
    partner: u32,
    cell: u32,
    name: Option<&str>,
    exterior: Option<(i32, i32)>,
    arrival: [f32; 3],
) -> Reference {
    let mut r = teleport_door(form, at, partner, cell, name, exterior);
    r.teleport.as_mut().unwrap().position = arrival;
    r
}

const GATE_AT: [f32; 3] = [2000.0, 2650.0, FLOOR_Z];
const RING_SALOON_AT: [f32; 3] = [1450.0, 2450.0, DECK_Z];
const RING_STUB_AT: [f32; 3] = [2550.0, 2450.0, DECK_Z];
const FLOOR_SHOP_AT: [f32; 3] = [1700.0, 2100.0, FLOOR_Z];
const FLOOR_SALOON_AT: [f32; 3] = [2300.0, 2100.0, FLOOR_Z];
const PIPE_AT: [f32; 3] = [1450.0, 1450.0, DECK_Z];
const GUARD_AT: [f32; 3] = [2550.0, 1950.0, DECK_Z];
const WALKER_AT: [f32; 3] = [2000.0, 2000.0, FLOOR_Z];
const SHOP_DOOR_AT: [f32; 3] = [0.0, -290.0, INSIDE_Z];
const SALOON_UP_AT: [f32; 3] = [-200.0, -290.0, INSIDE_Z];
const SALOON_DOWN_AT: [f32; 3] = [200.0, -290.0, INSIDE_Z];

fn town_cells(window: &mir::MapWindow) -> Vec<CellDoc> {
    let mut out = Vec::new();
    let (xs, ys) = window.cells(0);
    for y in ys {
        for x in xs.clone() {
            out.push(exterior_cell(x, y));
        }
    }
    let cell = out
        .iter_mut()
        .find(|c| matches!(c.location, CellLocation::Exterior { x: 0, y: 0, .. }))
        .unwrap();
    assert_eq!(cell.form, FormKey::new(PLUGIN, TOWN_CELL));
    cell.navmeshes = town_navmesh();
    let inside = [0.0, -200.0, INSIDE_Z];
    cell.references.extend([
        door(GATE, GATE_AT, 0xe100, 0xf100, None, Some((5, 5)), [0.0; 3]),
        door(
            RING_SALOON,
            RING_SALOON_AT,
            SALOON_UP,
            SALOON,
            Some("SynthSaloon"),
            None,
            inside,
        ),
        door(
            RING_STUB,
            RING_STUB_AT,
            0xe102,
            0xf102,
            Some("RingHouse"),
            None,
            inside,
        ),
        door(
            FLOOR_SHOP,
            FLOOR_SHOP_AT,
            SHOP_DOOR,
            SHOP,
            Some("SynthShop"),
            None,
            inside,
        ),
        door(
            FLOOR_SALOON,
            FLOOR_SALOON_AT,
            SALOON_DOWN,
            SALOON,
            Some("SynthSaloon"),
            None,
            inside,
        ),
        thing(WALKER, WALKER_AT, "NPC_"),
        thing(GUARD, GUARD_AT, "NPC_"),
        thing(PIPE, PIPE_AT, "ACTI"),
    ]);
    cell.references.sort_by(|a, b| a.form.cmp(&b.form));
    out
}

fn interior_cell(form: u32, name: &str, doors: Vec<Reference>, people: Vec<Reference>) -> CellDoc {
    let mut references = doors;
    references.extend(people);
    references.sort_by(|a, b| a.form.cmp(&b.form));
    CellDoc {
        schema_version: mir::SCHEMA_VERSION,
        form: FormKey::new(PLUGIN, form),
        editor_id: Some(format!("Synth{name}")),
        name: Some(format!("Crater {name}")),
        location: CellLocation::Interior,
        flags: 1,
        water_height: None,
        land: None,
        references,
        navmeshes: vec![navmesh(
            form + 1,
            &rectangle(-400.0, -300.0, 400.0, 300.0),
            INSIDE_Z,
        )],
    }
}

/// A door of an interior back to the town at `arrival`.
fn back_door(form: u32, at: [f32; 3], partner: u32, arrival: [f32; 3]) -> Reference {
    door(form, at, partner, TOWN_CELL, None, Some((0, 0)), arrival)
}

struct Town {
    projection: foundry_render::Projection,
    window: mir::MapWindow,
    inner: mir::MapWindow,
    sampler: GroundSampler,
    flat_sampler: GroundSampler,
    tiles: Vec<Vec<u8>>,
    squares: Vec<u16>,
    art: Vec<map_builder::ArtImage>,
    /// Pocket 0, pocket 1, the shop, the saloon.
    placements: [Vec<Placement>; 4],
    cells: Vec<CellDoc>,
    shop: Vec<CellDoc>,
    saloon: Vec<CellDoc>,
    critters: Vec<CritterPlacement>,
    shop_critters: Vec<CritterPlacement>,
    critter_art: Vec<map_builder::CritterArt>,
    base: BTreeMap<String, Vec<u8>>,
    split: LevelSplit,
}

fn town(with_gate: bool) -> Town {
    let projection = projection();
    let window = window(&projection);
    let inner = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
    let frame = frame(&window, &projection);
    let inside = frame_of(&inner, &projection);
    let at = |f: &Frame, p: [f32; 3]| f.hex_of_source(f64::from(p[0]), f64::from(p[1])).unwrap();
    let cells = town_cells(&window);
    let sampler = sampler(&window, flat);
    let split = split_levels(&cells, &frame, &sampler, &LevelOptions::default());
    let mut ground = vec![
        placement(
            0,
            at(&frame, FLOOR_SHOP_AT),
            Role::Door,
            true,
            &key(FLOOR_SHOP),
        ),
        placement(
            0,
            at(&frame, FLOOR_SALOON_AT),
            Role::Door,
            true,
            &key(FLOOR_SALOON),
        ),
        // Level 0's run draws every reference: these belong to level 1.
        placement(
            0,
            at(&frame, RING_SALOON_AT),
            Role::Door,
            true,
            &key(RING_SALOON),
        ),
        placement(1, at(&frame, PIPE_AT), Role::Scenery, false, &key(PIPE)),
    ];
    if with_gate {
        ground.push(placement(
            0,
            at(&frame, GATE_AT),
            Role::Door,
            true,
            &key(GATE),
        ));
    }
    let upper = vec![
        placement(
            0,
            at(&frame, RING_SALOON_AT),
            Role::Door,
            true,
            &key(RING_SALOON),
        ),
        placement(
            0,
            at(&frame, RING_STUB_AT),
            Role::Door,
            true,
            &key(RING_STUB),
        ),
        placement(1, at(&frame, PIPE_AT), Role::Scenery, false, &key(PIPE)),
    ];
    let shop_places = vec![placement(
        0,
        at(&inside, SHOP_DOOR_AT),
        Role::Door,
        true,
        &key(SHOP_DOOR),
    )];
    let saloon_places = vec![
        placement(
            0,
            at(&inside, SALOON_UP_AT),
            Role::Door,
            true,
            &key(SALOON_UP),
        ),
        placement(
            0,
            at(&inside, SALOON_DOWN_AT),
            Role::Door,
            true,
            &key(SALOON_DOWN),
        ),
    ];
    let shop = vec![interior_cell(
        SHOP,
        "Shop",
        vec![back_door(
            SHOP_DOOR,
            SHOP_DOOR_AT,
            FLOOR_SHOP,
            [1700.0, 2000.0, FLOOR_Z],
        )],
        vec![thing(KEEPER, [0.0, 100.0, INSIDE_Z], "NPC_")],
    )];
    let saloon = vec![interior_cell(
        SALOON,
        "Saloon",
        vec![
            back_door(
                SALOON_UP,
                SALOON_UP_AT,
                RING_SALOON,
                [1450.0, 2350.0, DECK_Z],
            ),
            back_door(
                SALOON_DOWN,
                SALOON_DOWN_AT,
                FLOOR_SALOON,
                [2300.0, 2000.0, FLOOR_Z],
            ),
        ],
        Vec::new(),
    )];
    Town {
        sampler,
        flat_sampler: GroundSampler::flat(INSIDE_Z),
        tiles: library(),
        squares: squares(),
        art: vec![
            image(ArtCategory::Scenery, 24, 50, 70, "door"),
            image(ArtCategory::Scenery, 12, 12, 40, "pipe"),
        ],
        placements: [ground, upper, shop_places, saloon_places],
        cells,
        shop,
        saloon,
        critters: vec![
            critter(
                0,
                &key(WALKER),
                "Floor walker",
                [WALKER_AT[0], WALKER_AT[1]],
                0.0,
            ),
            critter(0, &key(GUARD), "Guard", [GUARD_AT[0], GUARD_AT[1]], 0.0),
        ],
        shop_critters: vec![critter(0, &key(KEEPER), "Shopkeeper", [0.0, 100.0], 0.0)],
        critter_art: vec![sprite_set("resident", 3)],
        base: full_base(),
        projection,
        window,
        inner,
        split,
    }
}

fn frame_of(window: &mir::MapWindow, projection: &foundry_render::Projection) -> Frame {
    frame(window, projection)
}

/// The facts of the town as the converter would gather them.
fn facts(t: &Town) -> HubInput {
    let frame = frame(&t.window, &t.projection);
    let masks: Vec<Vec<bool>> = (0..2u8)
        .map(|level| {
            let options = BuildOptions {
                level: Some(t.split.exterior_level(level)),
                navmesh_only: true,
                ..BuildOptions::default()
            };
            walk::verdicts(&frame, &t.sampler, &t.cells, &[], &options)
                .0
                .iter()
                .map(|v| *v == walk::Verdict::Walkable)
                .collect()
        })
        .collect();
    let samples = WalkSamples::from_masks(&frame, &masks);
    let level = |p: [f32; 3]| t.split.level_of_point(p).unwrap();
    let exterior_door = |form: u32, p: [f32; 3], cell: u32, interior: bool, partner: u32| HubDoor {
        reference: key(form),
        level: level(p),
        position: p,
        target_cell: key(cell),
        target_interior: interior,
        partner: Some(key(partner)),
    };
    HubInput {
        name: "Crater".into(),
        stem: "crater".into(),
        exterior_cells: t.cells.iter().map(|c| c.form.to_string()).collect(),
        levels: vec![
            HubLevel {
                level: 0,
                samples: samples.elevations[0].clone(),
                height: FLOOR_Z,
            },
            HubLevel {
                level: 1,
                samples: samples.elevations[1].clone(),
                height: DECK_Z,
            },
            // A third level with ground and nothing on it.
            HubLevel {
                level: 2,
                samples: vec![[2000.0, 1400.0], [2040.0, 1400.0]],
                height: 700.0,
            },
        ],
        spacing: samples.spacing,
        crossings: HubCrossing::from_split(&t.split),
        doors: vec![
            exterior_door(GATE, GATE_AT, 0xf100, false, 0xe100),
            exterior_door(RING_SALOON, RING_SALOON_AT, SALOON, true, SALOON_UP),
            exterior_door(RING_STUB, RING_STUB_AT, 0xf102, true, 0xe102),
            exterior_door(FLOOR_SHOP, FLOOR_SHOP_AT, SHOP, true, SHOP_DOOR),
            exterior_door(FLOOR_SALOON, FLOOR_SALOON_AT, SALOON, true, SALOON_DOWN),
        ],
        content: vec![
            HubContent {
                reference: key(WALKER),
                name: "Floor walker".into(),
                kind: ContentKind::Person,
                level: level(WALKER_AT),
                position: WALKER_AT,
            },
            HubContent {
                reference: key(GUARD),
                name: "Guard".into(),
                kind: ContentKind::Person,
                level: level(GUARD_AT),
                position: GUARD_AT,
            },
            HubContent {
                reference: key(PIPE),
                name: "Leaking pipe".into(),
                kind: ContentKind::Quest,
                level: level(PIPE_AT),
                position: PIPE_AT,
            },
        ],
        landmarks: Vec::new(),
        interiors: vec![
            HubInterior {
                stem: "shop".into(),
                cells: vec![key(SHOP)],
                name: Some("Crater Shop".into()),
                doors: vec![HubInteriorDoor {
                    reference: key(SHOP_DOOR),
                    position: SHOP_DOOR_AT,
                    target_cell: key(TOWN_CELL),
                    target_interior: false,
                }],
                people: 1,
                quest: 0,
            },
            HubInterior {
                stem: "saloon".into(),
                cells: vec![key(SALOON)],
                name: Some("Crater Saloon".into()),
                doors: vec![
                    HubInteriorDoor {
                        reference: key(SALOON_UP),
                        position: SALOON_UP_AT,
                        target_cell: key(TOWN_CELL),
                        target_interior: false,
                    },
                    HubInteriorDoor {
                        reference: key(SALOON_DOWN),
                        position: SALOON_DOWN_AT,
                        target_cell: key(TOWN_CELL),
                        target_interior: false,
                    },
                ],
                people: 0,
                quest: 0,
            },
        ],
        other_stems: BTreeSet::new(),
        reserved_labels: BTreeSet::new(),
    }
}

fn elevation<'a>(
    t: &'a Town,
    k: usize,
    sampler: &'a GroundSampler,
    level: Option<map_builder::ExteriorLevel>,
    interior: Option<InteriorBuild>,
) -> ElevationInput<'a> {
    ElevationInput {
        sampler,
        ground: map_builder::GroundTiles {
            tiles: &t.tiles,
            squares: &t.squares,
        },
        art: &t.art,
        placements: &t.placements[k],
        blocked_hexes: &[],
        interior,
        level,
        backdrop: None,
    }
}

/// The hub's layer: pocket 0, pocket 1, the shop, the saloon (`hub` off:
/// `None` everywhere, and the town is the one map of two levels of
/// today, linked by the ramp).
fn layer<'a>(t: &'a Town, plan: Option<&HubPlan>) -> LayerInput<'a> {
    let pocket = |level: u8| MapInput {
        map_name: if level == 0 { "crater" } else { "crater1" },
        map_number: None,
        window: t.window,
        projection: &t.projection,
        elevations: vec![elevation(
            t,
            usize::from(level),
            &t.sampler,
            Some(t.split.exterior_level(level)),
            None,
        )],
        entrance_elevation: Some(0),
        cells: &t.cells,
        critters: &t.critters,
        options: BuildOptions {
            navmesh_only: true,
            hub: plan.and_then(|p| p.pocket_build(level)),
            ..BuildOptions::default()
        },
    };
    let interior =
        |name: &'a str, k: usize, cells: &'a [CellDoc], critters: &'a [CritterPlacement]| {
            MapInput {
                map_name: name,
                map_number: None,
                window: t.inner,
                projection: &t.projection,
                elevations: vec![elevation(
                    t,
                    k,
                    &t.flat_sampler,
                    None,
                    Some(InteriorBuild::new(INSIDE_Z)),
                )],
                entrance_elevation: None,
                cells,
                critters,
                options: BuildOptions {
                    hub: plan.and_then(|p| p.interior_build(name)),
                    ..BuildOptions::default()
                },
            }
        };
    let maps = match plan {
        Some(_) => vec![
            pocket(0),
            pocket(1),
            interior("shop", 2, &t.shop, &t.shop_critters),
            interior("saloon", 3, &t.saloon, &[]),
        ],
        None => vec![
            MapInput {
                map_name: "crater",
                map_number: None,
                window: t.window,
                projection: &t.projection,
                elevations: vec![
                    elevation(t, 0, &t.sampler, Some(t.split.exterior_level(0)), None),
                    elevation(t, 1, &t.sampler, Some(t.split.exterior_level(1)), None),
                ],
                entrance_elevation: Some(0),
                cells: &t.cells,
                critters: &t.critters,
                options: BuildOptions {
                    navmesh_only: true,
                    entrance_near: Some([2000.0, 2560.0]),
                    ..BuildOptions::default()
                },
            },
            interior("shop", 2, &t.shop, &t.shop_critters),
            interior("saloon", 3, &t.saloon, &[]),
        ],
    };
    LayerInput {
        landing: None,
        layer_id: "synthetic-hub",
        layer_name: "Synthetic hub",
        base_files: &t.base,
        critter_art: &t.critter_art,
        maps,
        stairs: if plan.is_some() {
            Vec::new()
        } else {
            t.split.stair_links(0)
        },
        options: LayerOptions::default(),
    }
}

fn parsed(built: &BuiltLayer, base: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, MapFile> {
    let tree = |files: Vec<(String, Vec<u8>)>| {
        MemoryDir::new(
            files
                .into_iter()
                .map(|(path, bytes)| (path, ByteSource::new(bytes).unwrap())),
        )
        .unwrap()
    };
    let mut files: Vec<(String, Vec<u8>)> = built
        .layer
        .files()
        .iter()
        .map(|(p, b)| (p.clone(), b.clone()))
        .collect();
    files.push((
        "vault-mod.toml".into(),
        built.layer.manifest_text().unwrap().into_bytes(),
    ));
    let vfs = LayeredVfs::new(
        Arc::new(tree(base.clone().into_iter().collect())),
        vec![vault_formats::ModLayer::from_tree("test", tree(files))],
    );
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    built
        .layer
        .manifest()
        .maps
        .iter()
        .map(|m| {
            let bytes = vfs.read(&format!("maps/{}", m.file)).unwrap();
            (
                m.file.clone(),
                MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).unwrap(),
            )
        })
        .collect()
}

/// Exit grids of elevation 0: hex -> destination map.
fn grids(map: &MapFile) -> BTreeMap<i32, i32> {
    map.objects.elevations[0]
        .iter()
        .filter_map(|o| match o.state {
            ObjectState::Other {
                detail: ObjectDetail::ExitGrid { map, .. },
                ..
            } => Some((o.hex.unwrap(), map)),
            _ => None,
        })
        .collect()
}

fn built_hub(with_gate: bool) -> (Town, HubPlan, BuiltLayer) {
    let t = town(with_gate);
    let plan = plan_hub(&facts(&t), &measure).unwrap();
    let built = build_layer(&layer(&t, Some(&plan))).unwrap();
    (t, plan, built)
}

#[test]
fn the_plan_builds_two_pockets_and_skips_the_empty_level() {
    let t = town(true);
    let plan = plan_hub(&facts(&t), &measure).unwrap();
    let levels: Vec<u8> = plan.pockets.iter().map(|p| p.level).collect();
    assert_eq!(levels, vec![0, 1]);
    assert_eq!(plan.pockets[0].stem, "crater");
    assert_eq!(plan.pockets[1].stem, "crater1");
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].level, 2);
    assert!(plan.skipped[0].reason.contains("no active content"));
    // The ramp is one crossing: one patch on each pocket.
    assert_eq!(plan.patches.len(), 2, "{:?}", plan.patches);
    assert_eq!(
        plan.patches
            .iter()
            .map(|p| p.level)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 1])
    );
    // Doors.
    let fate = |form: u32| {
        plan.doors
            .iter()
            .find(|d| d.reference == key(form))
            .unwrap()
            .fate
            .clone()
    };
    assert_eq!(fate(GATE), DoorFate::Portal);
    assert_eq!(fate(RING_SALOON), DoorFate::Interior("saloon".into()));
    assert_eq!(fate(FLOOR_SALOON), DoorFate::Interior("saloon".into()));
    assert_eq!(fate(FLOOR_SHOP), DoorFate::Interior("shop".into()));
    assert_eq!(fate(RING_STUB), DoorFate::Stub);
    let saloon = plan.interiors.iter().find(|i| i.stem == "saloon").unwrap();
    assert_eq!(saloon.town_doors, vec![key(SALOON_UP), key(SALOON_DOWN)]);
    // The saloon's main door is its floor door (the lower level).
    assert_eq!(saloon.main_door.as_ref().unwrap().0, key(FLOOR_SALOON));
    // Entrances: pockets, the shop (a person inside), the saloon.
    let order: Vec<&str> = plan.entrances.iter().map(|e| e.stem.as_str()).collect();
    assert_eq!(order, vec!["crater", "crater1", "shop", "saloon"]);
    // Labels: distinct, fitting, the hub's prefix dropped from interiors
    // only when needed.
    let labels: BTreeSet<&str> = plan.entrances.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels.len(), 4, "{labels:?}");
    for l in &labels {
        assert!(measure(l) <= LABEL_PIXELS, "{l}");
    }
    assert!(labels.contains("Crater Shop"), "{labels:?}");
    // A narrow measure shortens them and keeps them distinct.
    let narrow = |s: &str| 20 * s.chars().count() as u32;
    let tight = plan_hub(&facts(&t), &narrow).unwrap();
    let labels: BTreeSet<&str> = tight.entrances.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels.len(), 4, "{labels:?}");
    for l in &labels {
        assert!(narrow(l) <= LABEL_PIXELS, "{l}");
    }
    // The reachability table covers every content reference.
    assert_eq!(plan.content.len(), 3);
    assert!(plan.content.iter().all(|c| c.pocket.is_some()));
    // Deterministic.
    assert_eq!(plan, plan_hub(&facts(&t), &measure).unwrap());
}

#[test]
fn pockets_and_interiors_lead_to_the_town_map() {
    let (t, plan, built) = built_hub(true);
    let files = parsed(&built, &t.base);
    let by_stem = |stem: &str| {
        built
            .maps
            .iter()
            .find(|m| m.file == format!("maps/{stem}.map"))
            .unwrap()
    };
    let pocket0 = by_stem("crater");
    let pocket1 = by_stem("crater1");
    let shop = by_stem("shop");
    let saloon = by_stem("saloon");
    for map in [pocket0, pocket1] {
        assert_eq!(map.elevations.len(), 1);
        let hub = map.hub.as_ref().unwrap();
        // The ramp contact is a town-map exit on both pockets.
        let crossings: Vec<_> = hub
            .town_exits
            .iter()
            .filter(|e| e.kind == TownExitKind::Crossing)
            .collect();
        assert_eq!(crossings.len(), 1, "{:?}", hub);
        let written = grids(&files[map.file.trim_start_matches("maps/")]);
        for h in &crossings[0].grid_hexes {
            assert_eq!(written[h], TOWN_MAP);
            assert!(map.walkable[0][*h as usize]);
        }
        // No stairs between pockets.
        assert!(
            map.links
                .iter()
                .all(|l| l.kind != map_builder::LinkKind::Stairs)
        );
    }
    // Pocket doors lead into the interiors.
    let to = |map: &map_builder::BuiltMap, form: u32| {
        map.links
            .iter()
            .find(|l| l.from == key(form))
            .map(|l| l.to_file.clone())
    };
    assert_eq!(to(pocket0, FLOOR_SHOP).as_deref(), Some("maps/shop.map"));
    assert_eq!(
        to(pocket0, FLOOR_SALOON).as_deref(),
        Some("maps/saloon.map")
    );
    assert_eq!(to(pocket1, RING_SALOON).as_deref(), Some("maps/saloon.map"));
    // The ring's door into an interior outside the build keeps its stub.
    assert!(
        pocket1
            .report
            .exits
            .iter()
            .any(|e| e.door == key(RING_STUB))
    );
    // Both doors of the two-door interior, and the shop's, open the town
    // map: no interior door drops the player onto a pocket.
    for (map, doors) in [
        (saloon, vec![SALOON_UP, SALOON_DOWN]),
        (shop, vec![SHOP_DOOR]),
    ] {
        let hub = map.hub.as_ref().unwrap();
        let written = grids(&files[map.file.trim_start_matches("maps/")]);
        for form in doors {
            let exit = hub
                .town_exits
                .iter()
                .find(|e| e.from == key(form))
                .unwrap_or_else(|| panic!("{:?}", hub));
            assert_eq!(exit.kind, TownExitKind::Door);
            assert!(!exit.grid_hexes.is_empty());
            for h in &exit.grid_hexes {
                assert_eq!(written[h], TOWN_MAP);
            }
        }
        assert!(map.links.is_empty(), "{:?}", map.links);
        // The door objects are kept.
        assert!(
            map.objects
                .iter()
                .filter(|o| o.reference.starts_with(PLUGIN))
                .count()
                >= 1
        );
    }
    // The gate is placed, with town-map grids in front of it.
    let gate = pocket0
        .objects
        .iter()
        .find(|o| o.reference == key(GATE))
        .unwrap();
    let hub0 = pocket0.hub.as_ref().unwrap();
    let portal = hub0
        .town_exits
        .iter()
        .find(|e| e.from == key(GATE))
        .unwrap();
    assert_eq!(portal.kind, TownExitKind::Portal);
    assert_eq!(portal.door_hex, Some(gate.hex));
    let written = grids(&files["crater.map"]);
    for h in &portal.grid_hexes {
        assert_eq!(written[h], TOWN_MAP);
    }
    // Ownership: the ring's door and the pipe are not on pocket 0; the
    // guard stands on pocket 1 only.
    assert!(
        pocket0
            .objects
            .iter()
            .all(|o| o.reference != key(RING_SALOON)
                && o.reference != key(PIPE)
                && o.reference != key(GUARD))
    );
    assert!(pocket1.objects.iter().any(|o| o.reference == key(GUARD)));
    assert!(pocket1.objects.iter().any(|o| o.reference == key(PIPE)));
    assert!(hub0.dropped.iter().any(|d| d.starts_with(&key(GUARD))));
    // Entrances land on walkable, non-grid hexes in the main component.
    for map in [pocket0, pocket1, shop, saloon] {
        let hub = map.hub.as_ref().unwrap();
        let (e, hex, _) = hub.entrance.unwrap();
        assert_eq!(e, 0);
        assert!(map.walkable[0][hex as usize]);
        let written = grids(&files[map.file.trim_start_matches("maps/")]);
        assert!(!written.contains_key(&hex));
        assert_eq!(map.elevations[0].components.main, Some(0), "{}", map.file);
    }
    // What the sim stage is given: the ramp crosses to the other pocket,
    // the interiors' doors to the pocket of their partner door.
    let sim = plan.sim_exits(&built.maps);
    assert!(sim["crater"].iter().any(|e| e.3 == "crater1"));
    assert!(sim["crater1"].iter().any(|e| e.3 == "crater"));
    let saloon_to: BTreeSet<&str> = sim["saloon"].iter().map(|e| e.3.as_str()).collect();
    assert_eq!(saloon_to, BTreeSet::from(["crater", "crater1"]));
    assert!(sim.values().flatten().all(|e| e.0.starts_with("hub:")));
    // The account.
    let report = plan.finish(&built.maps);
    assert_eq!(report.entrances.len(), 4);
    assert_eq!(report.reach.len(), 3);
    for row in &report.reach {
        assert_eq!(row.reached, Some(true), "{row:?}");
    }
    let md = report.to_markdown();
    assert!(md.contains("### Reachability") && md.contains("level 2 not built"));
    // The labels are the maps' lookup names.
    let maps_txt = built.layer.files().get("data/maps.txt").unwrap();
    let table = MapsTable::parse(maps_txt, &mut Diagnostics::default()).unwrap();
    for e in &report.entrances {
        let text = String::from_utf8_lossy(maps_txt);
        assert!(
            text.contains(&format!("lookup_name={}\n", e.label)),
            "{}",
            e.label
        );
        let _ = &table;
    }
    // Layer checks passed (verify_links skips map -1); nothing one way but
    // the pocket doors into interiors, which come back by the town map.
    for one in &built.links.one_way {
        assert!(one.contains("crater"), "{one}");
    }
}

#[test]
fn a_gate_without_a_placement_still_gets_its_exit() {
    let (_, _, built) = built_hub(false);
    let pocket0 = &built.maps[0];
    let hub = pocket0.hub.as_ref().unwrap();
    let portal = hub.town_exits.iter().find(|e| e.from == key(GATE)).unwrap();
    assert_eq!(portal.door_hex, None);
    assert!(!portal.grid_hexes.is_empty());
    assert!(hub.notes.iter().any(|n| n.contains("no object")), "{hub:?}");
}

#[test]
fn the_hub_build_is_deterministic_and_off_changes_nothing() {
    let (_, _, a) = built_hub(true);
    let (_, _, b) = built_hub(true);
    assert_eq!(a.layer.files(), b.layer.files());
    // Hub off: the plain layer, and the same bytes with the hub fields
    // left at their defaults.
    let t = town(true);
    let plain = build_layer(&layer(&t, None)).unwrap();
    let mut input = layer(&t, None);
    for map in &mut input.maps {
        map.options.hub = None;
    }
    let again = build_layer(&input).unwrap();
    assert_eq!(plain.layer.files(), again.layer.files());
    assert!(plain.maps.iter().all(|m| m.hub.is_none()));
    let text = String::from_utf8_lossy(plain.layer.files().get("data/maps.txt").unwrap());
    let base = String::from_utf8_lossy(t.base.get("data/maps.txt").unwrap());
    assert_eq!(
        text.matches("lookup_name").count(),
        base.matches("lookup_name").count()
    );
}

#[test]
fn a_hub_needs_door_links() {
    let t = town(true);
    let plan = plan_hub(&facts(&t), &measure).unwrap();
    let mut input = layer(&t, Some(&plan));
    input.options.link_doors = false;
    let error = build_layer(&input).unwrap_err().to_string();
    assert!(error.contains("link_doors"), "{error}");
}
