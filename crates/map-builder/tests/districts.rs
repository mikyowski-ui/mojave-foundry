//! District sub-maps (contracts 12.3, `map_builder::districts`): a source
//! of two rooms joined by a long corridor, too wide for one view border,
//! split in two by `auto:2` and by a polygon; an elevated deck crossing the
//! seam; a split that strands ground and a seam into a missing district
//! refused. Every exit grid is followed on the maps parsed back.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use common::*;
use map_builder::districts::{
    self, DistrictSplit, MIN_SHARE, SplitPlan, SplitRequest, SplitSpec, WalkSamples,
};
use map_builder::walk::{self, Frame, Verdict};
use map_builder::{
    ArtCategory, BuildOptions, BuiltLayer, ElevationInput, ExteriorLevel, LayerInput, LayerOptions,
    LinkKind, MapInput, Placement, Role, build_layer, inside_view_border,
};
use mir::{CellDoc, FormKey, GroundSampler, MapWindow, WorldYaw};
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::{
    ByteSource, GameProfile, HexGrid, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Vfs,
};

const FLOOR_Z: f32 = 100.0;
const DECK_Z: f32 = 400.0;
/// Room A, the corridor, room B and the deck over the corridor (source
/// units): about 156 hexes from end to end, 78 each side of the middle.
const ROOM_A: [f32; 4] = [-3400.0, 1000.0, -1000.0, 3100.0];
const CORRIDOR: [f32; 4] = [-1000.0, 1900.0, 5100.0, 2200.0];
const ROOM_B: [f32; 4] = [5100.0, 1000.0, 7500.0, 3100.0];
const DECK: [f32; 4] = [1200.0, 2600.0, 2900.0, 2900.0];
/// The seam of the polygon splits.
const SEAM_X: f64 = 2050.0;

struct Source {
    projection: foundry_render::Projection,
    whole: MapWindow,
    sampler: GroundSampler,
    cells: Vec<CellDoc>,
    tiles: Vec<Vec<u8>>,
    squares: Vec<u16>,
    art: Vec<map_builder::ArtImage>,
    base: BTreeMap<String, Vec<u8>>,
    critter_art: Vec<map_builder::CritterArt>,
    critters: Vec<map_builder::CritterPlacement>,
    levels: Vec<ExteriorLevel>,
    /// A teleport door in room A whose arrival point is in room B.
    door: bool,
}

const SCENERY: u32 = 0xd001;
const CRATE: u32 = 0xd002;
const DOOR: u32 = 0xd010;
/// The door stands in room A by its north wall; it leads into room B.
const DOOR_AT: [f32; 3] = [-2200.0, 3000.0, FLOOR_Z];
const DOOR_ARRIVAL: [f32; 3] = [6300.0, 2700.0, FLOOR_Z];

/// Pushes the rectangle's two triangles, cut at cell borders, into the
/// navmesh of each cell it covers; returns the triangles' keys.
fn add_rect(cells: &mut [CellDoc], r: [f32; 4], z: f32, form: &mut u32) -> Vec<(String, u32)> {
    let mut keys = Vec::new();
    for cell in cells.iter_mut() {
        let mir::CellLocation::Exterior { x, y, .. } = cell.location else {
            continue;
        };
        let (cx0, cy0) = (x as f32 * 4096.0, y as f32 * 4096.0);
        let x0 = r[0].max(cx0 + 1.0);
        let y0 = r[1].max(cy0 + 1.0);
        let x1 = r[2].min(cx0 + 4095.0);
        let y1 = r[3].min(cy0 + 4095.0);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        *form += 1;
        let mesh = navmesh(*form, &rectangle(x0, y0, x1, y1), z);
        for i in 0..2 {
            keys.push((mesh.form.to_string(), i));
        }
        cell.navmeshes.push(mesh);
    }
    keys
}

fn source(deck: bool) -> Source {
    let projection = projection();
    let whole = MapWindow::from_center(CENTRE, projection.tile_units());
    let mut sampler = GroundSampler::default();
    let big = MapWindow::from_center(CENTRE, projection.tile_units() * 2.0);
    let (xs, ys) = big.cells(1);
    let mut cells = Vec::new();
    for y in ys {
        for x in xs.clone() {
            sampler.insert(x, y, &flat_land(x, y));
            cells.push(exterior_cell(x, y));
        }
    }
    let mut form = 0x5000;
    let mut ground = Vec::new();
    for r in [ROOM_A, CORRIDOR, ROOM_B] {
        ground.extend(add_rect(&mut cells, r, FLOOR_Z, &mut form));
    }
    let mut levels = Vec::new();
    if deck {
        let upper = add_rect(&mut cells, DECK, DECK_Z, &mut form);
        levels.push(ExteriorLevel {
            level: 0,
            triangles: Arc::new(ground.into_iter().collect()),
        });
        levels.push(ExteriorLevel {
            level: 1,
            triangles: Arc::new(upper.into_iter().collect()),
        });
    }
    // A scenery piece and a crate in room B by the corridor's end, both
    // B's: map A draws the scenery as context and leaves the crate out.
    let at = |id: u32, p: [f32; 3]| {
        let mut r = teleport_door(id, p, 0, 0, None, None);
        r.teleport = None;
        r
    };
    let corner = cells
        .iter()
        .position(|c| matches!(c.location, mir::CellLocation::Exterior { x: 0, y: 0, .. }))
        .unwrap();
    cells[corner]
        .references
        .push(at(SCENERY, [2350.0, 2300.0, FLOOR_Z]));
    cells[corner]
        .references
        .push(at(CRATE, [2250.0, 2300.0, FLOOR_Z]));
    Source {
        projection,
        whole,
        sampler,
        cells,
        tiles: library(),
        squares: squares(),
        art: vec![
            image(ArtCategory::Scenery, 20, 30, 40, "rock"),
            image(ArtCategory::Items, 16, 16, 50, "crate"),
        ],
        base: common::scenes::full_base(),
        critter_art: vec![sprite_set("resident", 3)],
        critters: vec![
            critter(0, &key(0xc001), "West walker", [-2200.0, 2000.0], 0.0),
            critter(0, &key(0xc002), "East walker", [6300.0, 2000.0], 0.0),
        ],
        levels,
        door: false,
    }
}

/// One cell's flat land at the floor's height.
fn flat_land(cx: i32, cy: i32) -> mir::LandDoc {
    let mut heights = Vec::with_capacity(mir::LAND_GRID * mir::LAND_GRID);
    heights.resize(mir::LAND_GRID * mir::LAND_GRID, FLOOR_Z);
    mir::LandDoc {
        form: FormKey::new(PLUGIN, 0x100 + ((cx + 8) * 16 + cy + 8) as u32),
        heights,
        normals: None,
        colors: None,
        layers: Vec::new(),
    }
}

fn key(id: u32) -> String {
    FormKey::new(PLUGIN, id).to_string()
}

impl Source {
    fn options(&self, level: Option<u8>) -> BuildOptions {
        // Cells without a navmesh are no ground (the land is flat).
        BuildOptions {
            level: level.map(|l| self.levels[usize::from(l)].clone()),
            navmesh_only: true,
            ..BuildOptions::default()
        }
    }

    /// The whole pass: the walkable samples of every elevation.
    fn samples(&self) -> WalkSamples {
        let frame = Frame::new(&self.whole, &self.projection).unwrap();
        let masks: Vec<Vec<bool>> = if self.levels.is_empty() {
            vec![self.mask(&frame, None)]
        } else {
            (0..self.levels.len() as u8)
                .map(|l| self.mask(&frame, Some(l)))
                .collect()
        };
        WalkSamples::from_masks(&frame, &masks)
    }

    fn mask(&self, frame: &Frame, level: Option<u8>) -> Vec<bool> {
        let (verdicts, _) =
            walk::verdicts(frame, &self.sampler, &self.cells, &[], &self.options(level));
        verdicts.iter().map(|v| *v == Verdict::Walkable).collect()
    }

    fn placements(&self, window: &MapWindow) -> Vec<Placement> {
        let frame = Frame::new(window, &self.projection).unwrap();
        let hex = |x: f64, y: f64| frame.hex_of_source(x, y).unwrap();
        let mut out = vec![
            placement(0, hex(2350.0, 2300.0), Role::Scenery, true, &key(SCENERY)),
            placement(1, hex(2250.0, 2300.0), Role::Container, true, &key(CRATE)),
        ];
        // Off this map's grid, the door is not handed over.
        let [x, y, _] = DOOR_AT;
        if self.door
            && let Some(at) = frame.hex_of_source(f64::from(x), f64::from(y))
        {
            out.push(placement(2, at, Role::Door, true, &key(DOOR)));
        }
        out
    }

    /// Adds the door of [`Source::door`].
    fn with_door(mut self) -> Self {
        // The exterior cell (0, 0), which both districts are built from.
        let cell = exterior_cell(0, 0).form;
        let mut door = teleport_door(DOOR, DOOR_AT, 0xd0ff, 0, None, Some((0, 0)));
        let teleport = door.teleport.as_mut().unwrap();
        teleport.cell.as_mut().unwrap().form = cell;
        teleport.position = DOOR_ARRIVAL;
        let west = self
            .cells
            .iter()
            .position(|c| matches!(c.location, mir::CellLocation::Exterior { x: -1, y: 0, .. }))
            .unwrap();
        self.cells[west].references.push(door);
        self.art
            .push(image(ArtCategory::Scenery, 24, 50, 70, "door"));
        self.door = true;
        self
    }
}

fn plan(source: &Source, spec: &SplitSpec) -> Result<SplitPlan, map_builder::BuildError> {
    districts::plan_split(&SplitRequest {
        name: "corr",
        spec,
        samples: &source.samples(),
        projection: &source.projection,
        yaw: &WorldYaw::identity(),
        centre: CENTRE,
        margin_hexes: districts::DEFAULT_MARGIN_HEXES,
        min_share: MIN_SHARE,
    })
}

fn west_polygon() -> SplitSpec {
    SplitSpec::Polygons(vec![
        Some(vec![
            [-6000.0, -2000.0],
            [SEAM_X, -2000.0],
            [SEAM_X, 6000.0],
            [-6000.0, 6000.0],
        ]),
        None,
    ])
}

/// Builds the districts of `plan` as one layer.
fn build(source: &Source, plan: &SplitPlan, close: bool) -> BuiltLayer {
    let placements: Vec<Vec<Placement>> = plan
        .districts
        .iter()
        .map(|d| source.placements(&d.window))
        .collect();
    let maps: Vec<MapInput> = plan
        .districts
        .iter()
        .enumerate()
        .map(|(k, d)| {
            let elevation = |level: Option<u8>| ElevationInput {
                sampler: &source.sampler,
                ground: map_builder::GroundTiles {
                    tiles: &source.tiles,
                    squares: &source.squares,
                },
                art: &source.art,
                placements: if level.unwrap_or(0) == 0 {
                    &placements[k]
                } else {
                    &[]
                },
                blocked_hexes: &[],
                interior: None,
                level: level.map(|l| source.levels[usize::from(l)].clone()),
                backdrop: None,
            };
            let elevations = if source.levels.is_empty() {
                vec![elevation(None)]
            } else {
                vec![elevation(Some(0)), elevation(Some(1))]
            };
            MapInput {
                map_name: ["corra", "corrb"][k],
                map_number: None,
                window: d.window,
                projection: &source.projection,
                elevations,
                entrance_elevation: Some(0),
                cells: &source.cells,
                critters: &source.critters,
                options: BuildOptions {
                    district: Some(plan.build(k)),
                    navmesh_only: true,
                    ..BuildOptions::default()
                },
            }
        })
        .collect();
    build_layer(&LayerInput {
        landing: None,
        layer_id: "synthetic-districts",
        layer_name: "Synthetic districts",
        base_files: &source.base,
        critter_art: &source.critter_art,
        maps,
        stairs: Vec::new(),
        options: LayerOptions {
            close_unreached: close,
            ..LayerOptions::default()
        },
    })
    .unwrap()
}

fn mounted(built: &BuiltLayer, base: &BTreeMap<String, Vec<u8>>) -> BTreeMap<u32, MapFile> {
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
                m.number,
                MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).unwrap(),
            )
        })
        .collect()
}

/// Exit grids of one elevation: hex -> (map, hex, elevation).
fn grids(map: &MapFile, elevation: usize) -> BTreeMap<i32, (i32, i32, i32)> {
    map.objects.elevations[elevation]
        .iter()
        .filter_map(|object| match object.state {
            ObjectState::Other {
                detail:
                    ObjectDetail::ExitGrid {
                        map,
                        hex,
                        elevation,
                        ..
                    },
                ..
            } => Some((object.hex.unwrap(), (map, hex, elevation))),
            _ => None,
        })
        .collect()
}

fn steps(a: i32, b: i32) -> i32 {
    HexGrid::lattice_distance(a, b).unwrap()
}

/// The checks every split layer passes: ownership, the view border, every
/// grid followed to a safe arrival on the same elevation, both ways.
fn check_layer(source: &Source, plan: &SplitPlan, built: &BuiltLayer) {
    let maps = mounted(built, &source.base);
    assert!(built.links.one_way.is_empty(), "{:?}", built.links.one_way);
    for (k, map) in built.maps.iter().enumerate() {
        let frame = Frame::new(&plan.districts[k].window, &source.projection).unwrap();
        for (e, walkable) in map.walkable.iter().enumerate() {
            for hex in (0..40_000).filter(|h| walkable[*h as usize]) {
                assert!(
                    inside_view_border(hex),
                    "map {k} e{e} hex {hex} off the border"
                );
                let p = districts::hex_source(&frame, hex).unwrap();
                assert_eq!(
                    plan.split.owner_of(p),
                    Some(k),
                    "map {k} walks another's hex"
                );
            }
        }
        let report = map.district.as_ref().unwrap();
        assert!(report.clipped.iter().all(|c| *c == 0));
        assert!(!report.seams.is_empty(), "map {k} has no seam");
        let file = &maps[&map.number];
        for (e, _) in map.walkable.iter().enumerate() {
            for (hex, (to, to_hex, to_e)) in grids(file, e) {
                let target = &maps[&(to as u32)];
                let real = built.maps.iter().find(|m| m.number == to as u32).unwrap();
                assert_eq!(to_e as usize, e, "a seam keeps the elevation");
                assert!(
                    real.walkable[e][to_hex as usize],
                    "grid {hex} arrives off the ground"
                );
                let there = grids(target, e);
                assert!(!there.contains_key(&to_hex), "grid {hex} arrives on a grid");
                assert!(
                    there.keys().all(|g| steps(*g, to_hex) >= 2),
                    "grid {hex} of map {k} arrives next to a grid"
                );
            }
        }
        for link in map.links.iter().filter(|l| l.kind == LinkKind::Seam) {
            assert!(link.returns);
            assert_eq!(link.elevation, link.to_elevation);
        }
    }
}

#[test]
fn auto_two_cuts_the_corridor_and_the_districts_cross_both_ways() {
    let source = source(false);
    let plan = plan(&source, &SplitSpec::Auto(2)).unwrap();
    assert_eq!(plan.districts.len(), 2);
    let [cut] = plan.cuts.as_slice() else {
        panic!("{:?}", plan.cuts)
    };
    // A cut across the corridor, between the rooms, crossing only the
    // corridor's few hexes (any line across it as steep as this costs the
    // same; the most even sides win).
    assert!(cut.normal[0].abs() > 0.9, "{cut:?}");
    let x = (cut.offset - cut.normal[1] * 2050.0) / cut.normal[0];
    assert!(
        x > f64::from(CORRIDOR[0]) && x < f64::from(CORRIDOR[2]),
        "{cut:?}"
    );
    assert!(cut.on_cut <= 12, "{cut:?}");
    assert!(
        cut.sides
            .iter()
            .all(|s| *s * 10 >= 3 * (cut.sides[0] + cut.sides[1]))
    );
    // District 0 is the western one.
    let west = districts::hex_source(
        &Frame::new(&plan.districts[0].window, &source.projection).unwrap(),
        100 * 200 + 100,
    )
    .unwrap();
    let east = districts::hex_source(
        &Frame::new(&plan.districts[1].window, &source.projection).unwrap(),
        100 * 200 + 100,
    )
    .unwrap();
    assert!(west[0] < east[0]);
    assert!(plan.districts.iter().all(|d| d.outside == 0));
    // The whole source does not fit one map.
    let all: Vec<[f64; 2]> = source.samples().elevations.concat();
    let (_, outside) = districts::fit_window(&source.projection, &all, CENTRE).unwrap();
    assert!(outside > 0, "the source is too wide for one view border");

    let built = build(&source, &plan, true);
    check_layer(&source, &plan, &built);
    // The critters: each on its own district only.
    assert_eq!(built.maps[0].report.critters.len(), 1);
    assert_eq!(built.maps[0].report.critters[0].reference, key(0xc001));
    assert_eq!(built.maps[1].report.critters[0].reference, key(0xc002));
    assert!(
        built
            .maps
            .iter()
            .all(|m| m.report.skipped_critters.is_empty())
    );
    assert_eq!(
        built.maps[0].district.as_ref().unwrap().other_critters,
        vec![key(0xc002)]
    );
    // B's scenery is context on A, its crate left out; both are B's
    // objects only.
    let a = built.maps[0].district.as_ref().unwrap();
    assert_eq!((a.context_placements, a.dropped_placements), (1, 1));
    let refs = |m: usize| -> BTreeSet<String> {
        built.maps[m]
            .objects
            .iter()
            .map(|o| o.reference.clone())
            .collect()
    };
    assert!(refs(0).is_disjoint(&[key(SCENERY), key(CRATE)].into()));
    assert!(refs(1).contains(&key(SCENERY)) && refs(1).contains(&key(CRATE)));
    // Squares far beyond the margin are blank.
    assert!(a.blanked_squares > 0);

    // A round trip: from a grid of A to B and back lands near the start.
    let a_seam = &a.seams[0];
    let crossing = &a_seam.crossings[a_seam.crossings.len() / 2];
    let b_report = built.maps[1].district.as_ref().unwrap();
    let back = b_report
        .seams
        .iter()
        .flat_map(|s| s.crossings.iter())
        .min_by_key(|c| {
            c.grid_hexes
                .iter()
                .map(|g| steps(*g, crossing.arrival_hex))
                .min()
                .unwrap()
        })
        .unwrap();
    let home = back.arrival_hex;
    let start = crossing.grid_hexes[0];
    assert!(
        steps(home, start) <= 6,
        "a round trip from hex {start} lands on hex {home}"
    );
    assert!(built.maps[0].walkable[0][home as usize]);

    // Deterministic.
    let again = build(&source, &plan, true);
    assert_eq!(again.layer.files(), built.layer.files());
    assert_eq!(plan, self::plan(&source, &SplitSpec::Auto(2)).unwrap());
}

#[test]
fn a_polygon_split_turns_with_the_yaw_and_builds() {
    let source = source(false);
    let plan = plan(&source, &west_polygon()).unwrap();
    let built = build(&source, &plan, true);
    check_layer(&source, &plan, &built);
    // The seam is at the polygon's edge.
    let frame = Frame::new(&plan.districts[0].window, &source.projection).unwrap();
    for seam in &built.maps[0].district.as_ref().unwrap().seams {
        for hex in seam.hexes() {
            let p = districts::hex_source(&frame, hex).unwrap();
            assert!((p[0] - SEAM_X).abs() < 150.0, "seam hex {hex} at {p:?}");
        }
    }
    // The same polygon given before a quarter turn owns the same ground of
    // the turned source.
    let yaw = WorldYaw::new(CENTRE, 90.0);
    let samples = source.samples();
    let turned = WalkSamples {
        spacing: samples.spacing,
        elevations: samples
            .elevations
            .iter()
            .map(|e| e.iter().map(|p| yaw.apply_xy64(p[0], p[1])).collect())
            .collect(),
    };
    let turned_plan = districts::plan_split(&SplitRequest {
        name: "corr",
        spec: &west_polygon(),
        samples: &turned,
        projection: &source.projection,
        yaw: &yaw,
        centre: CENTRE,
        margin_hexes: districts::DEFAULT_MARGIN_HEXES,
        min_share: MIN_SHARE,
    })
    .unwrap();
    let counts = |p: &SplitPlan| p.districts.iter().map(|d| d.samples).collect::<Vec<_>>();
    assert_eq!(counts(&turned_plan), counts(&plan));
}

#[test]
fn an_elevated_deck_crosses_the_seam_on_its_own_elevation() {
    let source = source(true);
    let plan = plan(&source, &west_polygon()).unwrap();
    assert!(plan.districts.iter().all(|d| d.per_elevation[1] > 0));
    let built = build(&source, &plan, false);
    check_layer(&source, &plan, &built);
    for map in &built.maps {
        let report = map.district.as_ref().unwrap();
        assert!(
            report.seams.iter().any(|s| s.elevation == 1),
            "{:?}",
            report.seams
        );
        assert!(report.seams.iter().any(|s| s.elevation == 0));
        assert!(
            map.links
                .iter()
                .any(|l| l.kind == LinkKind::Seam && l.elevation == 1 && l.to_elevation == 1)
        );
    }
}

#[test]
fn a_split_that_strands_ground_is_refused() {
    let source = source(false);
    // Two polygons that leave room B out.
    let spec = SplitSpec::Polygons(vec![
        Some(vec![
            [-6000.0, -2000.0],
            [0.0, -2000.0],
            [0.0, 6000.0],
            [-6000.0, 6000.0],
        ]),
        Some(vec![
            [0.0, -2000.0],
            [4000.0, -2000.0],
            [4000.0, 6000.0],
            [0.0, 6000.0],
        ]),
    ]);
    let error = plan(&source, &spec).unwrap_err().to_string();
    assert!(error.contains("strands"), "{error}");
    // One district for the whole source does not fit the border.
    let wide = SplitSpec::Polygons(vec![
        Some(vec![
            [-9000.0, -9000.0],
            [9000.0, -9000.0],
            [9000.0, 9000.0],
            [-9000.0, 9000.0],
        ]),
        None,
    ]);
    let error = plan(&source, &wide).unwrap_err().to_string();
    assert!(error.contains("view border"), "{error}");
}

#[test]
fn a_seam_into_a_missing_district_is_refused() {
    let source = source(false);
    let plan = plan(&source, &west_polygon()).unwrap();
    let placements = source.placements(&plan.districts[0].window);
    let input = LayerInput {
        landing: None,
        layer_id: "synthetic-districts",
        layer_name: "Synthetic districts",
        base_files: &source.base,
        critter_art: &source.critter_art,
        maps: vec![MapInput {
            map_name: "corra",
            map_number: None,
            window: plan.districts[0].window,
            projection: &source.projection,
            elevations: vec![ElevationInput {
                sampler: &source.sampler,
                ground: map_builder::GroundTiles {
                    tiles: &source.tiles,
                    squares: &source.squares,
                },
                art: &source.art,
                placements: &placements,
                blocked_hexes: &[],
                interior: None,
                level: None,
                backdrop: None,
            }],
            entrance_elevation: None,
            cells: &source.cells,
            critters: &source.critters,
            options: BuildOptions {
                district: Some(plan.build(0)),
                navmesh_only: true,
                ..BuildOptions::default()
            },
        }],
        stairs: Vec::new(),
        options: LayerOptions::default(),
    };
    let error = build_layer(&input).unwrap_err().to_string();
    assert!(error.contains("not a map of the layer"), "{error}");
}

#[test]
fn stairs_move_to_the_district_owning_each_landing() {
    let split = DistrictSplit::new(
        "corr",
        vec![
            districts::Region::HalfPlanes(vec![districts::HalfPlane {
                normal: [-1.0, 0.0],
                offset: -SEAM_X,
            }]),
            districts::Region::Rest,
        ],
        8,
    )
    .unwrap();
    let landing = |x: f32| map_builder::Landing {
        map: 0,
        elevation: 0,
        point: [x, 2000.0, FLOOR_Z],
    };
    let stairs = vec![map_builder::StairLink {
        label: "ramp".into(),
        ends: [landing(1000.0), landing(3000.0)],
    }];
    let (kept, dropped) = districts::assign_stairs(&stairs, &split, 0, &[4, 5]);
    assert!(dropped.is_empty());
    assert_eq!((kept[0].ends[0].map, kept[0].ends[1].map), (4, 5));
}

#[test]
fn a_teleport_into_another_district_leads_to_its_map() {
    let source = source(false).with_door();
    let plan = plan(&source, &west_polygon()).unwrap();
    let built = build(&source, &plan, true);
    check_layer(&source, &plan, &built);
    let doors: Vec<_> = built.maps[0]
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Door)
        .collect();
    let [door] = doors.as_slice() else {
        panic!("{:?}", built.maps[0].report.skipped_teleports)
    };
    assert_eq!(door.from, key(DOOR));
    assert_eq!(
        door.to_number, built.maps[1].number,
        "the district owning the arrival"
    );
    let frame = Frame::new(&plan.districts[1].window, &source.projection).unwrap();
    let p = districts::hex_source(&frame, door.to_hex).unwrap();
    assert!((p[0] - f64::from(DOOR_ARRIVAL[0])).hypot(p[1] - f64::from(DOOR_ARRIVAL[1])) < 800.0);
    // Map B does not hold the door at all.
    assert!(built.maps[1].links.iter().all(|l| l.kind != LinkKind::Door));
    assert!(
        built.maps[1]
            .objects
            .iter()
            .all(|o| o.reference != key(DOOR))
    );
}
