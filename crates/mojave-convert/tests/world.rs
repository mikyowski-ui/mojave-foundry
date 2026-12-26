//! The whole-world partitioner (`mojave_convert::world`) on a small
//! synthetic world built in memory: map markers (two sharing a window), a
//! stacked town and a flat one, an enclosed worldspace tied to the main one
//! by a door, a multi-cell cluster, a locked interior, an isolated one, a
//! remote one, an interior without navmesh and a test worldspace that is
//! skipped.

use std::collections::{BTreeMap, BTreeSet};

use mojave_convert::world::config::{Kind, Override, WorldConfig};
use mojave_convert::world::facts::{
    ClusterRow, CrossingRow, ExitRow, ExteriorRef, InteriorRow, MarkerRow, Triangle, WorldFacts,
    WorldRow,
};
use mojave_convert::world::partition::{
    self, Entry, Limits, OverrideLayer, PartitionError, Request,
};
use mojave_convert::world::{self, project, spacing};

const MAIN: &str = "test.esm:000001";
const INNER: &str = "test.esm:000002";
const TEST_WORLD: &str = "test.esm:000003";
const SIDE: f32 = 8192.0;

fn key(n: u32) -> String {
    format!("test.esm:{n:06x}")
}

/// Two triangles covering the square of `half` around `centre` at `z`.
fn square(centre: [f32; 2], half: f32, z: f32) -> Vec<Triangle> {
    let [x, y] = centre;
    let a = [x - half, y - half, z];
    let b = [x + half, y - half, z];
    let c = [x + half, y + half, z];
    let d = [x - half, y + half, z];
    vec![[a, b, c], [a, c, d]]
}

fn cell_of(at: [f32; 2]) -> (i32, i32) {
    (
        (at[0] / 4096.0).floor() as i32,
        (at[1] / 4096.0).floor() as i32,
    )
}

fn interior(n: u32, editor: &str, triangles: u64) -> InteriorRow {
    InteriorRow {
        form: key(n),
        editor_id: Some(editor.to_owned()),
        name: Some(editor.to_owned()),
        id: editor.to_ascii_lowercase(),
        references: 3,
        navmesh_triangles: triangles,
        ..InteriorRow::default()
    }
}

fn exit(cell: u32, world: &str, at: [f32; 2], door: u32, locked: bool) -> ExitRow {
    ExitRow {
        cell: key(cell),
        world: world.to_owned(),
        at,
        outer_door: key(door),
        inner_door: key(door + 1),
        locked,
        key: locked,
    }
}

fn reference(n: u32, world: &str, at: [f32; 2], quest: bool, door: bool) -> ExteriorRef {
    ExteriorRef {
        form: key(n),
        world: world.to_owned(),
        at,
        quest,
        named_person: false,
        door,
        quests: Vec::new(),
    }
}

fn facts() -> WorldFacts {
    let mut f = WorldFacts {
        game: "fo3".into(),
        plugin: "test.esm".into(),
        ..WorldFacts::default()
    };
    f.worlds.insert(
        MAIN.into(),
        WorldRow {
            form: MAIN.into(),
            editor_id: "Main".into(),
            name: Some("The Main".into()),
            map_cells: Some([[-10, 10], [10, -10]]),
            ..WorldRow::default()
        },
    );
    f.worlds.insert(
        INNER.into(),
        WorldRow {
            form: INNER.into(),
            editor_id: "InnerWorld".into(),
            name: Some("Inner Court".into()),
            ..WorldRow::default()
        },
    );
    f.worlds.insert(
        TEST_WORLD.into(),
        WorldRow {
            form: TEST_WORLD.into(),
            editor_id: "TestQAZone".into(),
            ..WorldRow::default()
        },
    );
    let marker = |n: u32, editor: &str, name: &str, at: [f32; 2]| MarkerRow {
        form: key(n),
        editor_id: Some(editor.into()),
        name: Some(name.into()),
        world: MAIN.into(),
        at,
        ..MarkerRow::default()
    };
    let a = [-20000.0, 0.0];
    let b = [20000.0, 0.0];
    f.markers = vec![
        marker(0x10, "TownAMarker", "Alpha Town", a),
        marker(0x11, "TownA2Marker", "Alpha Gate", [-19000.0, 1000.0]),
        marker(0x12, "TownBMarker", "Beta Town", b),
        marker(0x13, "NorthPostMarker", "North Post", [0.0, 30000.0]),
    ];
    // Content: quest references by the towns, a door into the inner
    // worldspace in Beta's window, wilderness far off, a test world.
    let mut n = 0x1000;
    let mut push = |f: &mut WorldFacts, world: &str, at: [f32; 2], quest: bool, door: bool| {
        f.exterior_refs.push(reference(n, world, at, quest, door));
        n += 1;
    };
    for k in 0..6 {
        push(
            &mut f,
            MAIN,
            [a[0] + 300.0 * k as f32, a[1] + 200.0],
            true,
            false,
        );
        push(
            &mut f,
            MAIN,
            [b[0] - 250.0 * k as f32, b[1] - 100.0],
            true,
            false,
        );
    }
    push(&mut f, MAIN, [0.0, 30100.0], false, false);
    push(&mut f, MAIN, [20500.0, 500.0], false, true);
    push(&mut f, MAIN, [0.0, -30000.0], false, true);
    for k in 0..5 {
        push(&mut f, MAIN, [40000.0 + k as f32, 40000.0], false, false);
    }
    for k in 0..4 {
        push(
            &mut f,
            INNER,
            [500.0 + 100.0 * k as f32, 500.0],
            true,
            false,
        );
    }
    push(&mut f, INNER, [500.0, 500.0], false, true);
    push(&mut f, TEST_WORLD, [0.0, 0.0], false, false);
    for r in f.exterior_refs.clone() {
        if let Some(w) = f.worlds.get_mut(&r.world) {
            w.cells_with_references.insert(cell_of(r.at));
        }
    }
    f.exterior_refs.sort_by(|x, y| x.form.cmp(&y.form));
    // Navmesh: Alpha stacked (a deck over a quarter of the ground), Beta
    // flat, the inner world flat.
    let mut file = |world: &str, tris: Vec<Triangle>| {
        for t in tris {
            let c = cell_of([t[0][0], t[0][1]]);
            f.navmesh
                .entry((world.to_owned(), c.0, c.1))
                .or_default()
                .push(t);
        }
    };
    file(MAIN, square(a, 3000.0, 0.0));
    file(MAIN, square(a, 1500.0, 500.0));
    file(MAIN, square(b, 3000.0, 0.0));
    file(INNER, square([500.0, 500.0], 2000.0, 0.0));
    // Interiors and clusters.
    let mut clusters = Vec::new();
    // A two-cell cluster entered from Beta.
    f.interiors
        .insert(key(0x100), interior(0x100, "BetaHall", 40));
    f.interiors
        .insert(key(0x101), interior(0x101, "BetaCellar", 40));
    clusters.push(ClusterRow {
        root: key(0x100),
        cells: vec![key(0x100), key(0x101)],
        exits: vec![exit(0x100, MAIN, [20100.0, 100.0], 0x500, false)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x12)),
    });
    // Alpha: a locked armoury and eight houses.
    f.interiors
        .insert(key(0x110), interior(0x110, "AlphaArmoury", 30));
    clusters.push(ClusterRow {
        root: key(0x110),
        cells: vec![key(0x110)],
        exits: vec![exit(0x110, MAIN, [-20100.0, 0.0], 0x510, true)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x10)),
    });
    for k in 0..8u32 {
        let cell = 0x120 + k;
        f.interiors
            .insert(key(cell), interior(cell, &format!("AlphaHouse{k}"), 20));
        clusters.push(ClusterRow {
            root: key(cell),
            cells: vec![key(cell)],
            exits: vec![exit(
                cell,
                MAIN,
                [-20500.0 + 150.0 * k as f32, -300.0],
                0x600 + 2 * k,
                false,
            )],
            anchor_world: Some(MAIN.into()),
            anchor_marker: Some(key(0x10)),
        });
    }
    // Remote: its door stands in the wilderness; it hangs off Beta.
    f.interiors
        .insert(key(0x130), interior(0x130, "FarBunker", 25));
    clusters.push(ClusterRow {
        root: key(0x130),
        cells: vec![key(0x130)],
        exits: vec![exit(0x130, MAIN, [0.0, -30000.0], 0x700, false)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x12)),
    });
    // Isolated: no door out.
    f.interiors
        .insert(key(0x140), interior(0x140, "DreamVault", 25));
    clusters.push(ClusterRow {
        root: key(0x140),
        cells: vec![key(0x140)],
        exits: Vec::new(),
        anchor_world: None,
        anchor_marker: None,
    });
    // No navmesh: left out.
    f.interiors
        .insert(key(0x150), interior(0x150, "BetaShed", 0));
    clusters.push(ClusterRow {
        root: key(0x150),
        cells: vec![key(0x150)],
        exits: vec![exit(0x150, MAIN, [19800.0, -200.0], 0x710, false)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x12)),
    });
    // The inner worldspace's own house.
    f.interiors
        .insert(key(0x160), interior(0x160, "InnerHouse", 25));
    clusters.push(ClusterRow {
        root: key(0x160),
        cells: vec![key(0x160)],
        exits: vec![exit(0x160, INNER, [600.0, 600.0], 0x720, false)],
        anchor_world: Some(INNER.into()),
        anchor_marker: None,
    });
    f.clusters = clusters;
    f.crossings = vec![CrossingRow {
        from_world: MAIN.into(),
        from: [20500.0, 500.0],
        to_world: INNER.into(),
        to: [500.0, 500.0],
    }];
    f
}

fn config() -> WorldConfig {
    WorldConfig::from_toml(
        "name = \"test-world\"\ngame = \"fo3\"\nplugins = [\"Test.esm\"]\n\
         main_worldspace = \"Main\"\nskip_worldspaces = [\"TestQA*\"]\n\
         start = \"Alpha Town\"\nstart_known = [\"Alpha*\"]\n",
    )
    .unwrap()
}

fn limits() -> Limits {
    Limits {
        first_map: 152,
        base_areas: (0..49).collect(),
        window_side: SIDE,
    }
}

fn run(
    facts: &WorldFacts,
    config: &WorldConfig,
    limits: &Limits,
    layers: &BTreeMap<usize, OverrideLayer>,
    filter: &[String],
) -> Result<partition::Partition, PartitionError> {
    partition::partition(&Request {
        facts,
        config,
        limits,
        override_layers: layers,
        filter,
        base_windows: None,
    })
}

fn area<'a>(p: &'a partition::Partition, name: &str) -> &'a partition::Area {
    p.areas.iter().find(|a| a.name == name).unwrap_or_else(|| {
        panic!(
            "no area {name}: {:?}",
            p.areas.iter().map(|a| &a.name).collect::<Vec<_>>()
        )
    })
}

#[test]
fn the_world_is_partitioned_by_markers_worldspaces_and_clusters() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let names: BTreeSet<&str> = p.areas.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Alpha Gate",
            "Alpha Town",
            "Beta Town",
            "Inner Court",
            "North Post"
        ]
        .into_iter()
        .collect(),
        "one area per marker (Alpha Gate shares Alpha's window); the test world is skipped"
    );
    let alpha = area(&p, "Alpha Town");
    assert_eq!(alpha.markers.len(), 1);
    assert_eq!(alpha.kind, Kind::Hub, "{}", alpha.kind_from);
    let m = alpha.measure.as_ref().unwrap();
    assert!(m.covered_share > 0.2 && m.covered_share < 0.3, "{m:?}");
    assert_eq!(m.interiors_in_window, 9);
    // A hub: every free interior an entrance; the locked armoury none.
    assert_eq!(alpha.entrances.len(), 1 + 8);
    assert!(
        alpha
            .no_entrance
            .iter()
            .any(|(_, why)| why.contains("locked"))
    );
    let beta = area(&p, "Beta Town");
    assert_eq!(beta.kind, Kind::Open, "{}", beta.kind_from);
    // Open: the exterior and the remote bunker.
    let remote: Vec<&partition::PlannedMap> = p
        .maps
        .iter()
        .filter(|m| m.entry == Some(Entry::Remote))
        .collect();
    assert_eq!(remote.len(), 1);
    assert_eq!(beta.entrances.len(), 2);
    assert!(beta.entrances.contains(&remote[0].stem));
    // The two-cell cluster: both cells Beta's, linked by doors.
    let hall: Vec<&partition::PlannedMap> = p
        .maps
        .iter()
        .filter(|m| m.cluster.as_deref() == Some(key(0x100).as_str()))
        .collect();
    assert_eq!(hall.len(), 2);
    assert!(hall.iter().all(|m| m.entry == Some(Entry::Door)));
    // Isolated: built, of no area.
    let dream = p
        .maps
        .iter()
        .find(|m| m.interior_editor_id.as_deref() == Some("DreamVault"))
        .unwrap();
    assert_eq!(dream.area, None);
    assert_eq!(dream.entry, Some(Entry::Isolated));
    // No navmesh: left out with the reason.
    assert!(
        p.left_out
            .interiors
            .iter()
            .any(|(c, why)| c == "BetaShed" && why.contains("navmesh"))
    );
    assert!(
        p.left_out
            .worlds_skipped
            .iter()
            .any(|(w, _)| w == "TestQAZone")
    );
    // The wilderness: counted, never a map of its own.
    assert!(p.left_out.exterior_references >= 5);
    assert_eq!(p.maps.iter().filter(|m| m.is_exterior()).count(), 4);
    // The start: Alpha's first entrance, Alpha known.
    assert_eq!(p.maps[0].stem, p.start);
    assert!(alpha.start_known && !beta.start_known);
    // Every marker marks its own area.
    assert_eq!(p.marker_areas.len(), 4);
    // Stems: distinct, 1 to 8 letters and digits.
    let stems: BTreeSet<&str> = p.maps.iter().map(|m| m.stem.as_str()).collect();
    assert_eq!(stems.len(), p.maps.len());
    assert!(
        stems
            .iter()
            .all(|s| (1..=8).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric()))
    );
}

#[test]
fn areas_keep_their_geography_on_the_world_map() {
    let f = facts();
    let mut p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let report = project::project(&mut p, &f, [1400, 1500]);
    let at = |n: &str| area(&p, n).map_xy;
    assert!(at("Alpha Town")[0] < at("Beta Town")[0], "west of");
    assert!(at("North Post")[1] < at("Alpha Town")[1], "north is up");
    // The inner worldspace, tied by its door at Beta, sits by Beta.
    let (i, b) = (at("Inner Court"), at("Beta Town"));
    assert!(
        (i[0] - b[0]).abs() <= 30 && (i[1] - b[1]).abs() <= 30,
        "{i:?} {b:?}"
    );
    assert!(report.rect_from.contains("MNAM"));
    // Inside the margins, and no two circles meet.
    for a in &p.areas {
        let [x, y] = a.map_xy;
        assert!(
            (60..=1340).contains(&x) && (60..=1440).contains(&y),
            "{}: {:?}",
            a.name,
            a.map_xy
        );
    }
    for (k, a) in p.areas.iter().enumerate() {
        for b in &p.areas[..k] {
            let d =
                ((a.map_xy[0] - b.map_xy[0]).pow(2) + (a.map_xy[1] - b.map_xy[1]).pow(2)) as f64;
            assert!(
                d.sqrt() >= f64::from(project::AREA_GAP_PX),
                "{} {}",
                a.name,
                b.name
            );
        }
    }
}

/// `city_spacing`: off leaves the plan and its report as they are, byte for
/// byte; `large` gives the two areas that share a spot a large circle each
/// and says so.
#[test]
fn city_spacing_is_off_unless_the_world_file_asks_for_it() {
    use mojave_convert::world::config::CitySpacing;
    use vault_formats::fallout2::city::AreaSize;
    let f = facts();
    let world = [1400, 1500];
    let mut p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let mut report = project::project(&mut p, &f, world);
    let seen = |p: &partition::Partition, r: &project::Projection| {
        (serde_json::to_string(p).unwrap(), format!("{r:?}"))
    };
    let before = seen(&p, &report);
    assert_eq!(config().city_spacing, CitySpacing::Off);
    spacing::space(&mut p, &mut report, world, config().city_spacing);
    assert_eq!(seen(&p, &report), before);

    let sizes = |p: &partition::Partition| {
        let points: Vec<[i32; 2]> = p.areas.iter().map(|a| a.map_xy).collect();
        project::area_sizes(&points, world)
    };
    assert!(sizes(&p).contains(&AreaSize::Small));
    spacing::space(&mut p, &mut report, world, CitySpacing::Large);
    assert!(sizes(&p).iter().all(|s| *s == AreaSize::Large));
    assert!(report.spacing.unwrap().starts_with("large: "));
    assert!(area(&p, "Alpha Town").map_xy[0] < area(&p, "Beta Town").map_xy[0]);
}

#[test]
fn a_world_over_the_map_cap_fails_naming_the_limit() {
    let f = facts();
    let tight = Limits {
        first_map: 995,
        ..limits()
    };
    let error = run(&f, &config(), &tight, &BTreeMap::new(), &[]).unwrap_err();
    let text = error.to_string();
    assert!(matches!(error, PartitionError::Cap { .. }), "{text}");
    assert!(text.contains("MAX_MAP = 999"), "{text}");
    assert!(text.contains("maps.txt"), "{text}");
    let crowded = Limits {
        base_areas: (0..998).collect(),
        ..limits()
    };
    let text = run(&f, &config(), &crowded, &BTreeMap::new(), &[])
        .unwrap_err()
        .to_string();
    assert!(text.contains("MAX_AREA = 999"), "{text}");
}

#[test]
fn a_subset_keeps_its_areas_and_degrades_links_to_stubs() {
    let f = facts();
    let filter = vec!["Beta*".to_owned()];
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &filter).unwrap();
    assert_eq!(p.areas.len(), 1);
    assert_eq!(p.areas[0].name, "Beta Town");
    assert!(
        p.maps.iter().all(|m| m.area == Some(0)),
        "no isolated or foreign map"
    );
    // The door into the inner worldspace now leads out of the build.
    assert!(p.stub_estimate >= 1);
    // The start falls back to the subset's first area.
    assert_eq!(p.start, p.areas[0].entrances[0]);
    assert!(p.notes.iter().any(|n| n.contains("outside the subset")));
    // A marker editor id filter and a worldspace filter.
    let p = run(
        &f,
        &config(),
        &limits(),
        &BTreeMap::new(),
        &["TownBMarker".to_owned(), "InnerWorld".to_owned()],
    )
    .unwrap();
    assert_eq!(p.areas.len(), 2);
    let none = run(
        &f,
        &config(),
        &limits(),
        &BTreeMap::new(),
        &["Nowhere".to_owned()],
    );
    assert!(none.unwrap_err().to_string().contains("matches no area"));
}

#[test]
fn a_subset_keeps_the_isolated_maps_its_scripts_lead_to() {
    let mut f = facts();
    let filter = vec!["Beta*".to_owned()];
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &filter).unwrap();
    let dream = |p: &partition::Partition| {
        p.maps
            .iter()
            .any(|m| m.interior_editor_id.as_deref() == Some("DreamVault"))
    };
    assert!(!dream(&p), "an isolated map no script leads to is left out");
    // A script of a reference standing on a Beta Town exterior names a
    // reference in the dream vault.
    let beta = p.maps.iter().find(|m| m.is_exterior()).unwrap();
    f.script_links
        .push(mojave_convert::world::facts::ScriptLink {
            from_interior: None,
            from_world: beta.worldspace.clone(),
            at: beta.centre.unwrap(),
            to_interior: key(0x140),
        });
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &filter).unwrap();
    assert!(
        dream(&p),
        "kept: {:?}",
        p.maps.iter().map(|m| &m.stem).collect::<Vec<_>>()
    );
    assert!(
        p.maps
            .iter()
            .filter(|m| m.area.is_none())
            .all(|m| m.interior_editor_id.as_deref() == Some("DreamVault"))
    );
}

#[test]
fn overrides_set_the_kind_and_plug_in_a_layers_maps() {
    let f = facts();
    let mut c = config();
    c.overrides = vec![
        Override {
            area: "TownAMarker".into(),
            kind: Some(Kind::Open),
            name: Some("Alpha".into()),
            ..Override::default()
        },
        Override {
            area: "TownBMarker".into(),
            layer: Some("beta.layer.toml".into()),
            ..Override::default()
        },
    ];
    let mut table = toml::Table::new();
    table.insert("loot".into(), toml::Value::Boolean(true));
    let layer = OverrideLayer {
        file: "beta.layer.toml".into(),
        exteriors: vec![(
            "betatown".into(),
            "Main".into(),
            [20500.0, 0.0],
            table.clone(),
        )],
        interiors: vec![("hall".into(), "BetaHall".into(), table)],
        ..OverrideLayer::default()
    };
    let layers: BTreeMap<usize, OverrideLayer> = [(1usize, layer)].into_iter().collect();
    let p = run(&f, &c, &limits(), &layers, &[]).unwrap();
    let alpha = area(&p, "Alpha");
    assert_eq!(alpha.kind, Kind::Open);
    assert!(alpha.kind_from.contains("override"));
    let beta = area(&p, "Beta Town");
    assert_eq!(beta.entrances[0], "betatown", "the layer's stem");
    assert!(beta.override_of.is_some());
    let betatown = p.maps.iter().find(|m| m.stem == "betatown").unwrap();
    assert_eq!(
        betatown.centre,
        Some([20500.0, 0.0]),
        "the layer's window, not moved"
    );
    assert!(betatown.table.is_some());
    assert!(p.maps.iter().any(|m| m.stem == "hall"));
    // Its kind is still measured: flat Beta stays open.
    assert!(beta.kind_from.starts_with("measured"));
}

#[test]
fn the_partition_and_its_files_are_deterministic() {
    let f = facts();
    let a = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let b = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    assert_eq!(a, b);
    let text_a = world::layer_text(&a, &config(), &BTreeMap::new()).unwrap();
    let text_b = world::layer_text(&b, &config(), &BTreeMap::new()).unwrap();
    assert_eq!(text_a, text_b);
    assert_eq!(
        serde_json::to_string(&world::areas_file(&a, None, &BTreeMap::new())).unwrap(),
        serde_json::to_string(&world::areas_file(&b, None, &BTreeMap::new())).unwrap()
    );
    assert!(!text_a.contains('\\'), "no host path in the layer file");
}

#[test]
fn the_written_layer_file_reads_back_as_a_world_layer() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = serde_json::to_string_pretty(&p).unwrap();
    std::fs::write(dir.path().join(world::PLAN_FILE), &plan).unwrap();
    let text = world::layer_text(&p, &config(), &BTreeMap::new()).unwrap();
    let layer = mojave_convert::layer::LayerSpec::from_toml(&text, dir.path()).unwrap();
    assert_eq!(layer.maps.len(), p.maps.len());
    assert_eq!(layer.world.as_deref(), Some(plan.as_str()));
    assert!(
        !layer.close_unreached,
        "a world is not reached from its start's links"
    );
    let worlds: BTreeSet<&str> = layer
        .maps
        .iter()
        .filter(|m| m.slice.interior.is_none())
        .map(|m| m.slice.worldspace.as_str())
        .collect();
    assert_eq!(
        worlds,
        ["InnerWorld", "Main"].into_iter().collect(),
        "maps of two worldspaces"
    );
    assert_eq!(layer.maps[0].slice.map_stem(), p.start);
    // Every exterior has its way off to the town map, and so has every
    // interior the player enters from the town map; no other interior.
    for m in &layer.maps {
        assert_eq!(m.slice.world_exit == Some(true), m.slice.interior.is_none());
        let planned = p
            .maps
            .iter()
            .find(|x| x.stem == m.slice.map_stem())
            .unwrap();
        let entered = p.areas.iter().any(|a| a.entrances.contains(&planned.stem));
        assert_eq!(
            m.slice.town_exit == Some(true),
            planned.entry == Some(Entry::Remote) && entered,
            "{}",
            planned.stem
        );
    }
    assert!(layer.maps.iter().any(|m| m.slice.town_exit == Some(true)));
    // `world-areas.json` numbers the areas after the base's.
    let file = world::areas_file(&p, None, &BTreeMap::new());
    assert_eq!(file.areas[0].area, 49);
    assert!(!file.built);
    assert!(file.isolated_maps.iter().any(|s| s == "dreamvau"));
}

#[test]
fn a_map_stage_error_names_its_map() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let stem = p.maps[1].stem.clone();
    let a = format!("map: input: map {stem}: no walkable hex is left for the entrance");
    let b = format!("map: input: map {stem}, elevation 1: no hex is walkable");
    let c = format!("map: verify maps/{stem}.map: item or container 1 stands on hex 2");
    for e in [a, b, c] {
        assert_eq!(
            world::failing_map(&e, &p).as_deref(),
            Some(stem.as_str()),
            "{e}"
        );
    }
    assert_eq!(world::failing_map("map: input: map nowhere: x", &p), None);
    // Left out, the map's area loses it; the report lists the error.
    let mut q = p.clone();
    let exclude: BTreeMap<String, String> =
        [(stem.clone(), "boom".to_owned())].into_iter().collect();
    world::drop_failed(&mut q, &exclude);
    assert!(q.maps.iter().all(|m| m.stem != stem));
    assert!(q.areas.iter().all(|a| !a.entrances.contains(&stem)));
    assert!(
        q.left_out
            .interiors
            .iter()
            .any(|(_, why)| why.contains("boom"))
    );
}

#[test]
fn a_one_way_link_mismatch_names_a_map() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let a = p.maps[1].stem.clone();
    let b = p.maps[2].stem.clone();
    let e = format!(
        "map: verify links: one-way links written {{\"zzzz_001.map elevation 0 -> {a}.map elevation 0\", \"{b}.map elevation 0 -> {a}.map elevation 1\"}}, planned {{\"{b}.map elevation 0 -> {a}.map elevation 1\"}}"
    );
    assert_eq!(world::failing_map(&e, &p).as_deref(), Some(a.as_str()));
}

#[test]
fn a_view_border_refusal_names_every_map() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let (a, b) = (p.maps[1].stem.clone(), p.maps[3].stem.clone());
    let e = format!(
        "world: map {a}: entry hex 1405 is outside the engine's view border; map {b}: entry hex 20019 is outside the engine's view border"
    );
    assert_eq!(world::failing_maps(&e, &p), vec![a, b]);
    // Built flat, an interior seeks its entrance mid-floor.
    let mut q = p.clone();
    let hall = q
        .maps
        .iter_mut()
        .find(|m| m.interior_editor_id.as_deref() == Some("BetaHall"))
        .unwrap();
    hall.flat = true;
    hall.interior_centre = Some([10.0, 20.0]);
    let text = world::layer_text(&q, &config(), &BTreeMap::new()).unwrap();
    assert!(text.contains("entrance = [10.0, 20.0]"), "{text}");
    assert!(text.contains("storeys = \"one\""));
}

/// A marker the player never sees (contracts 14.107) gives no area: not in
/// another marker's window, and not on empty ground. Where the only door of
/// a stretch stands it keeps the window, named after what is behind the
/// door. An interior anchored to one of them goes to the nearest shown one.
#[test]
fn a_marker_the_player_never_sees_gives_no_area_but_at_a_door_of_its_own() {
    let far = [0.0, -90_000.0];
    let mut f = facts();
    for (n, at) in [
        (0x20, [-18_500.0, 500.0]),
        (0x21, [60_000.0, 60_000.0]),
        (0x22, far),
    ] {
        f.markers.push(MarkerRow {
            form: key(n),
            editor_id: Some(format!("QX{n:02x}")),
            world: MAIN.into(),
            at,
            never_shown: true,
            ..MarkerRow::default()
        });
    }
    f.exterior_refs
        .push(reference(0x9000, MAIN, far, false, true));
    f.interiors.insert(key(0x190), interior(0x190, "Hut", 4));
    f.clusters.push(ClusterRow {
        root: key(0x190),
        cells: vec![key(0x190)],
        exits: vec![exit(0x190, MAIN, far, 0x9000, false)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x13)),
    });
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let before = run(&facts(), &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    assert!(p.areas.iter().all(|a| !a.name.starts_with("QX")));
    assert!(!p.marker_areas.contains_key(&key(0x20)));
    assert!(!p.marker_areas.contains_key(&key(0x21)));
    let hut = area(&p, "Hut");
    assert_eq!(hut.markers, vec![key(0x22)]);
    assert_eq!(hut.maps.len(), 2, "the window and the interior");
    // Nothing else moves, comes or goes.
    assert_eq!(p.areas.len(), before.areas.len() + 1);
    let centre = |p: &partition::Partition, name: &str| {
        let stem = &area(p, name).entrances[0];
        p.maps.iter().find(|m| &m.stem == stem).unwrap().centre
    };
    for a in &before.areas {
        assert_eq!(centre(&p, &a.name), centre(&before, &a.name), "{}", a.name);
    }
    // Shown after all: an area like any other.
    f.markers.iter_mut().for_each(|m| m.never_shown = false);
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    assert_eq!(p.areas.len(), before.areas.len() + 3);
}

#[test]
fn a_marker_in_another_markers_window_has_its_own_area() {
    let f = facts();
    let mut p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let a = p.areas.iter().position(|a| a.name == "Alpha Town").unwrap();
    let g = p.areas.iter().position(|a| a.name == "Alpha Gate").unwrap();
    let gate = &p.areas[g];
    assert_eq!(gate.satellite_of, Some(a));
    assert!(
        g > a,
        "after its primary, so the shared map is the primary's"
    );
    assert_eq!(gate.markers, vec![key(0x11)]);
    assert_eq!(gate.entrance_marker.as_deref(), Some(key(0x11).as_str()));
    // Its one entrance is Alpha's exterior map; the interiors stay Alpha's.
    assert_eq!(gate.entrances, vec![p.areas[a].entrances[0].clone()]);
    assert!(gate.maps.is_empty());
    assert_eq!(p.areas[a].entrances.len(), 1 + 8);
    // ShowMap of each marker marks its own area.
    assert_eq!(p.marker_areas[&key(0x11)], g);
    assert_eq!(p.marker_areas[&key(0x10)], a);
    assert!(
        p.left_out
            .markers_sharing
            .iter()
            .any(|(m, _)| m == &key(0x11))
    );
    // Its own place on the world map, north-east of Alpha's marker.
    let report = project::project(&mut p, &f, [1400, 1500]);
    assert!(report.unplaced.is_empty());
    let (ga, aa) = (p.areas[g].map_xy, p.areas[a].map_xy);
    assert_ne!(ga, aa);
    assert!((ga[0] - aa[0]).abs() <= 40 && (ga[1] - aa[1]).abs() <= 40);
    // A subset naming only the satellite keeps its primary for the map.
    let q = run(
        &f,
        &config(),
        &limits(),
        &BTreeMap::new(),
        &["Alpha Gate".to_owned()],
    )
    .unwrap();
    let names: BTreeSet<&str> = q.areas.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Alpha Gate", "Alpha Town"].into_iter().collect());
    let sat = q.areas.iter().find(|a| a.name == "Alpha Gate").unwrap();
    assert_eq!(q.areas[sat.satellite_of.unwrap()].name, "Alpha Town");
    // The written areas file puts the satellite at its marker's place.
    let at: BTreeMap<usize, (i32, i32)> = [(g, (0, 12345))].into_iter().collect();
    let file = world::areas_file(&p, None, &at);
    assert_eq!(file.areas[g].entrances[0].hex, 12345);
    assert_eq!(file.areas[g].marker.as_deref(), Some(key(0x11).as_str()));
}

#[test]
fn a_satellite_keeps_the_interiors_whose_doors_stand_on_no_map() {
    let before = run(&facts(), &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let far = [60_000.0, 0.0];
    let with = |locked: bool| {
        let mut f = facts();
        f.exterior_refs
            .push(reference(0x9000, MAIN, far, false, true));
        f.interiors.insert(key(0x190), interior(0x190, "Hut", 4));
        f.clusters.push(ClusterRow {
            root: key(0x190),
            cells: vec![key(0x190)],
            exits: vec![exit(0x190, MAIN, far, 0x9000, locked)],
            anchor_world: Some(MAIN.into()),
            anchor_marker: Some(key(0x11)),
        });
        run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap()
    };
    let p = with(false);
    let gate = area(&p, "Alpha Gate");
    assert!(gate.satellite_of.is_some());
    // The window's map first, where the marker is; the hut behind it.
    assert_eq!(gate.entrances[0], area(&before, "Alpha Gate").entrances[0]);
    assert_eq!(gate.entrances[1..], gate.maps[..]);
    assert_eq!(gate.maps.len(), 1);
    // No other area changes.
    assert_eq!(p.areas.len(), before.areas.len());
    for a in before.areas.iter().filter(|a| a.name != "Alpha Gate") {
        assert_eq!(area(&p, &a.name).entrances, a.entrances, "{}", a.name);
    }
    // A locked door is not passed.
    let p = with(true);
    let gate = area(&p, "Alpha Gate");
    assert_eq!(gate.entrances, area(&before, "Alpha Gate").entrances);
    assert_eq!(gate.no_entrance.len(), 1);
}

/// Two marker windows close beside each other (the gap between them
/// narrower than a window) and quest anchors (`ExteriorRef::quests`): one
/// alone in the wilderness, one just past the first window's edge, in the
/// gap.
fn anchor_world(anchors: &[[f32; 2]]) -> WorldFacts {
    let mut f = WorldFacts {
        game: "fo3".into(),
        plugin: "test.esm".into(),
        ..WorldFacts::default()
    };
    f.worlds.insert(
        MAIN.into(),
        WorldRow {
            form: MAIN.into(),
            editor_id: "Main".into(),
            name: Some("The Main".into()),
            map_cells: Some([[-20, 20], [20, -20]]),
            ..WorldRow::default()
        },
    );
    let marker = |n: u32, name: &str, at: [f32; 2]| MarkerRow {
        form: key(n),
        editor_id: Some(format!("{name}Marker")),
        name: Some(name.into()),
        world: MAIN.into(),
        at,
        ..MarkerRow::default()
    };
    f.markers = vec![
        marker(0x10, "West", [0.0, 0.0]),
        marker(0x11, "East", [SIDE * 1.5, 0.0]),
    ];
    // A door by each marker (content each window keeps).
    f.exterior_refs
        .push(reference(0x20, MAIN, [-300.0, 100.0], false, true));
    f.exterior_refs.push(reference(
        0x21,
        MAIN,
        [SIDE * 1.5 + 300.0, 100.0],
        false,
        true,
    ));
    for (k, at) in anchors.iter().enumerate() {
        let mut r = reference(0x100 + k as u32, MAIN, *at, true, false);
        r.quests = vec!["MainQuest01".into()];
        f.exterior_refs.push(r);
    }
    f.exterior_refs.sort_by(|a, b| a.form.cmp(&b.form));
    f
}

fn anchor_config(extra: &str) -> WorldConfig {
    WorldConfig::from_toml(&format!(
        "name = \"anchor-world\"\ngame = \"fo3\"\nplugins = [\"Test.esm\"]\n\
         main_worldspace = \"Main\"\nstart = \"West\"\nstart_known = [\"West\"]\n{extra}"
    ))
    .unwrap()
}

#[test]
fn a_quest_anchor_alone_gets_a_window_and_one_past_an_edge_moves_that_window() {
    let lone = [0.0, -6.0 * SIDE];
    let past_edge = [SIDE * 0.5 + 400.0, 0.0];
    let f = anchor_world(&[lone, past_edge]);
    // Without the rule both stay out, and the report says which quests.
    let off = run(
        &f,
        &anchor_config("quest_anchor_min_points = 0\n"),
        &limits(),
        &BTreeMap::new(),
        &[],
    )
    .unwrap();
    assert_eq!(off.left_out.quest_anchors.len(), 2);
    assert_eq!(off.left_out.quest_anchors[0].2, ["MainQuest01"]);
    let exteriors = |p: &partition::Partition| p.maps.iter().filter(|m| m.is_exterior()).count();
    assert_eq!(exteriors(&off), 2);
    // With it (the default): the lone anchor gets its own window, joined
    // to the nearest area; the first window moves to take the other (no
    // window fits in the gap), keeping its marker and door.
    let on = run(&f, &anchor_config(""), &limits(), &BTreeMap::new(), &[]).unwrap();
    assert!(
        on.left_out.quest_anchors.is_empty(),
        "{:?}",
        on.left_out.quest_anchors
    );
    assert_eq!(exteriors(&on), 3);
    assert_eq!(on.areas.len(), 2, "an anchor window makes no area");
    assert!(
        on.notes.iter().any(|n| n.contains("1 anchor windows")),
        "{:?}",
        on.notes
    );
    assert!(
        on.notes.iter().any(|n| n.contains("1 windows moved")),
        "{:?}",
        on.notes
    );
    let half = SIDE * 0.5;
    let holds =
        |c: [f32; 2], at: [f32; 2]| (at[0] - c[0]).abs() < half && (at[1] - c[1]).abs() < half;
    let c = on
        .maps
        .iter()
        .filter_map(|m| m.centre)
        .find(|c| holds(*c, [0.0, 0.0]))
        .expect("the west window");
    for at in [[0.0, 0.0], [-300.0, 100.0], past_edge] {
        assert!(holds(c, at), "{at:?} outside the moved window at {c:?}");
    }
    // Deterministic.
    let again = run(&f, &anchor_config(""), &limits(), &BTreeMap::new(), &[]).unwrap();
    assert_eq!(again, on);
}

#[test]
fn a_window_whose_door_leads_inside_joins_the_area_its_interior_anchors_to() {
    // The window's centre is nearer West's marker.
    let lone = [0.0, -6.0 * SIDE];
    let mut f = anchor_world(&[lone]);
    let window_area = |f: &WorldFacts| {
        let p = run(f, &anchor_config(""), &limits(), &BTreeMap::new(), &[]).unwrap();
        let map = p
            .maps
            .iter()
            .find(|m| m.centre.is_some_and(|c| c[1] < -5.0 * SIDE))
            .expect("the anchor's window");
        p.areas
            .iter()
            .find(|a| a.maps.contains(&map.stem))
            .map(|a| (a.name.clone(), a.maps.len()))
    };
    assert_eq!(window_area(&f), Some(("West".into(), 2)));
    // A door there into a bunker that anchors to East: the window and the
    // bunker are East's.
    f.interiors
        .insert(key(0x200), interior(0x200, "Bunker", 30));
    f.clusters.push(ClusterRow {
        root: key(0x200),
        cells: vec![key(0x200)],
        exits: vec![exit(0x200, MAIN, lone, 0x210, false)],
        anchor_world: Some(MAIN.into()),
        anchor_marker: Some(key(0x11)),
    });
    assert_eq!(window_area(&f), Some(("East".into(), 3)));
}

#[test]
fn every_map_a_map_stage_error_lists_is_found_at_once() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let (a, b, c) = (
        p.maps[1].stem.clone(),
        p.maps[2].stem.clone(),
        p.maps[3].stem.clone(),
    );
    // The builder's entrance check, the clearance check and the link check
    // each list every map they refuse, one part each.
    let entrance = format!(
        "map: input: map {a}: no walkable hex is left for the entrance (walkable hexes by elevation: 0 / 3); map {b}: no walkable hex is left for the entrance (walkable hexes by elevation: 0)"
    );
    assert_eq!(
        world::failing_maps(&entrance, &p),
        vec![a.clone(), b.clone()]
    );
    let clearance = format!(
        "map: verify clearance: map {c}: item or container 7 (test.esm:000099) stands on hex 2 of elevation 0, on or beside an exit grid or arrival of a link (the arrival of test.esm:000098 from {a}); map {c}: item or container 8 stands on hex 3 of elevation 0, on or beside an exit grid or arrival of a link (an exit grid of test.esm:000097)"
    );
    assert_eq!(world::failing_maps(&clearance, &p), vec![c.clone()]);
    let links = format!(
        "map: verify links: one-way links differ from the plan: map {b}: {a}.map elevation 0 -> {b}.map elevation 0 is one way as written, planned with a way back; map {a}: zzzz_001.map elevation 0 -> {a}.map elevation 0 is one way as written, planned with a way back"
    );
    assert_eq!(world::failing_maps(&links, &p), vec![b, a]);
}

#[test]
fn arriving_on_an_exterior_makes_the_areas_around_it_known() {
    let f = facts();
    let mut p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    // Areas on a line, 10,000 units apart; a radius of 15,000 reaches the
    // next one only.
    for (k, a) in p.areas.iter_mut().enumerate() {
        a.world_xy = Some([10_000.0 * k as f32, 0.0]);
    }
    p.discovery_radius = 15_000.0;
    let numbers: Vec<u32> = (0..p.areas.len() as u32).map(|k| 100 + k).collect();
    let by_stem: BTreeMap<String, (u32, i32, i32)> = p
        .maps
        .iter()
        .enumerate()
        .map(|(k, m)| (m.stem.clone(), (200 + k as u32, 0, 1)))
        .collect();
    let marks = world::discovery(&p, &by_stem, &numbers);
    assert!(!marks.is_empty());
    let markerless = p
        .areas
        .iter()
        .position(|a| a.markers.is_empty())
        .expect("synthetic world includes an enclosed markerless child worldspace");
    let mut saw_adjacent_markered = false;
    let mut saw_adjacent_markerless = false;
    for m in p.maps.iter().filter(|m| m.is_exterior()) {
        let number = by_stem[&m.stem].0;
        let area = m.area.expect("an exterior of an area");
        let known = &marks[&number];
        assert!(known.contains(&numbers[area]), "{known:?}");
        let own: Vec<usize> = (0..p.areas.len())
            .filter(|b| *b == area || p.areas[*b].entrances.contains(&m.stem))
            .collect();
        for (b, n) in numbers.iter().enumerate() {
            let is_own = own.contains(&b);
            let near = own.iter().any(|o| (b as i64 - *o as i64).abs() <= 1);
            if !near {
                assert!(!known.contains(n), "map {} marks area {b}", m.stem);
            } else if !is_own {
                if p.areas[b].markers.is_empty() {
                    saw_adjacent_markerless = true;
                    assert!(
                        !known.contains(n),
                        "map {} must not mark markerless child-worldspace area {b} by proximity",
                        m.stem
                    );
                } else {
                    saw_adjacent_markered = true;
                    assert!(
                        known.contains(n),
                        "map {} should mark adjacent marker-backed area {b} by proximity",
                        m.stem
                    );
                }
            }
        }
    }
    assert!(saw_adjacent_markered);
    assert!(saw_adjacent_markerless);
    // The markerless child-worldspace area is still marked known when arriving
    // on its own exterior map.
    let inner_map = p
        .maps
        .iter()
        .find(|m| m.is_exterior() && m.area == Some(markerless))
        .expect("enclosed child worldspace has an exterior map");
    assert!(marks[&by_stem[&inner_map.stem].0].contains(&numbers[markerless]));
    // No interior marks anything.
    for m in p.maps.iter().filter(|m| !m.is_exterior()) {
        assert!(!marks.contains_key(&by_stem[&m.stem].0));
    }
    // The program assembles for the Fallout 2 words.
    let (first, behind) = (*marks.keys().next().unwrap(), 4_321);
    let finds = BTreeMap::from([(first, BTreeSet::from([behind]))]);
    let source = world::discovery_source(&marks, &finds);
    // An entrance that is found on a map shows with it, all others are.
    let shown =
        "    push.i 104\n    push.i 4321\n    push.i 1\n    push.i -1\n    metarule3\n    pop\n";
    assert_eq!(source.matches(shown).count(), 1);
    let at = source.find(shown).unwrap();
    assert!(source[..at].contains(&format!("push.a not_{first}\n")));
    assert!(source[at..].contains(&format!("not_{first}:\n")));
    assert!(source.contains("map_enter_p_proc"));
    assert!(source.contains("mark_area_known"));
    // Each mark only for an area not known yet (metarule 17 reads 0): a
    // mark of an area entered before would demote it, and its next entry
    // would skip the town map.
    let marks_n = source.matches("    mark_area_known").count();
    assert_eq!(source.matches("    metarule\n").count(), marks_n);
    assert_eq!(source.matches("    push.i 17\n").count(), marks_n);
    emit::int::assemble(&source, &emit::int::Words::FALLOUT2.with_mods(true)).unwrap();
}

#[test]
fn discovery_does_not_leak_across_dlc_worldspaces() {
    let f = facts();
    let mut p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    // Place all areas at the exact same world_xy so distance is 0, then put
    // the second marker-backed area into a separate DLC plugin & worldspace
    // and add a third area whose marker is in the DLC plugin but inside the
    // main worldspace (like a DLC entry marker in Wasteland / WastelandNV).
    for a in &mut p.areas {
        a.world_xy = Some([0.0, 0.0]);
    }
    let first_markered = p
        .areas
        .iter()
        .position(|a| !a.markers.is_empty())
        .expect("first marker area");
    let second_markered = p
        .areas
        .iter()
        .enumerate()
        .find(|(i, a)| *i != first_markered && !a.markers.is_empty())
        .expect("second marker area")
        .0;
    p.areas[first_markered].worldspace = "WastelandNV".to_owned();
    p.areas[first_markered].markers = vec!["base.esm:000001".to_owned()];
    p.areas[second_markered].worldspace = "DLCExpeditionWorld".to_owned();
    p.areas[second_markered].markers = vec!["dlc.esm:000002".to_owned()];
    let mut dlc_entry = p.areas[first_markered].clone();
    dlc_entry.name = "DLC Entry".to_owned();
    dlc_entry.worldspace = "WastelandNV".to_owned();
    dlc_entry.markers = vec!["dlc.esm:000003".to_owned()];
    dlc_entry.entrances.clear();
    dlc_entry.maps.clear();
    let dlc_entry_idx = p.areas.len();
    p.areas.push(dlc_entry);

    p.discovery_radius = 16_384.0;
    let numbers: Vec<u32> = (0..p.areas.len() as u32).map(|k| 100 + k).collect();
    let by_stem: BTreeMap<String, (u32, i32, i32)> = p
        .maps
        .iter()
        .enumerate()
        .map(|(k, m)| (m.stem.clone(), (200 + k as u32, 0, 1)))
        .collect();
    let marks = world::discovery(&p, &by_stem, &numbers);
    let base_map = p
        .maps
        .iter()
        .find(|m| m.is_exterior() && m.area == Some(first_markered))
        .expect("base exterior map");
    let base_known = &marks[&by_stem[&base_map.stem].0];
    assert!(
        base_known.contains(&numbers[dlc_entry_idx]),
        "a DLC marker placed in the main worldspace stays discoverable by proximity"
    );
    assert!(
        !base_known.contains(&numbers[second_markered]),
        "a separate DLC worldspace must not be discovered from the main worldspace"
    );
}

#[test]
fn a_coupled_nudge_shifts_a_movable_neighbour_to_take_a_quest_anchor() {
    let real_side = 14_000.0f32;
    let mut f = WorldFacts {
        game: "fo3".into(),
        ..WorldFacts::default()
    };
    f.worlds.insert(
        MAIN.into(),
        WorldRow {
            form: MAIN.into(),
            editor_id: "Main".into(),
            name: Some("The Main".into()),
            map_cells: Some([[-20, 20], [20, -20]]),
            ..WorldRow::default()
        },
    );
    let marker = |n: u32, name: &str, at: [f32; 2]| MarkerRow {
        form: key(n),
        editor_id: Some(format!("{name}Marker")),
        name: Some(name.into()),
        world: MAIN.into(),
        at,
        ..MarkerRow::default()
    };
    // Two movable windows only 600 units apart: West at 0 (right edge +7,000)
    // and East at 14,600 (left edge +7,600). Anchor at 7,300 stands in the
    // 600-unit crack (too narrow for any 4,000-unit window, and a strict single
    // nudge of West or East collides with the other).
    f.markers = vec![
        marker(0x10, "West", [0.0, 0.0]),
        marker(0x11, "East", [14_600.0, 0.0]),
    ];
    let mut a = reference(0x100, MAIN, [7_300.0, 0.0], true, false);
    a.quests = vec!["MainQuest01".into()];
    f.exterior_refs.push(a);

    let lim = Limits {
        first_map: 100,
        base_areas: BTreeSet::new(),
        window_side: real_side,
    };
    let p = run(&f, &anchor_config(""), &lim, &BTreeMap::new(), &[]).unwrap();
    assert!(
        p.left_out.quest_anchors.is_empty(),
        "coupled nudge should take the crack anchor: {:?}",
        p.left_out.quest_anchors
    );
    let exteriors: Vec<_> = p.maps.iter().filter(|m| m.is_exterior()).collect();
    assert_eq!(exteriors.len(), 2, "no extra window needed");
    let c0 = exteriors[0].centre.unwrap();
    let c1 = exteriors[1].centre.unwrap();
    assert!(
        (c0[0] - c1[0]).abs() >= real_side || (c0[1] - c1[1]).abs() >= real_side,
        "windows must not overlap: {c0:?} vs {c1:?}"
    );
}

#[test]
fn a_gap_between_fixed_windows_gets_a_narrower_anchor_window_with_valid_readability() {
    let real_side = 14_000.0f32;
    let mut f = WorldFacts {
        game: "fo3".into(),
        ..WorldFacts::default()
    };
    f.worlds.insert(
        MAIN.into(),
        WorldRow {
            form: MAIN.into(),
            editor_id: "Main".into(),
            name: Some("The Main".into()),
            map_cells: Some([[-20, 20], [20, -20]]),
            ..WorldRow::default()
        },
    );
    let marker = |n: u32, name: &str, at: [f32; 2]| MarkerRow {
        form: key(n),
        editor_id: Some(format!("{name}Marker")),
        name: Some(name.into()),
        world: MAIN.into(),
        at,
        ..MarkerRow::default()
    };
    // West fixed at [0, 0] (right edge 7,000), East fixed at [21,000, 0]
    // (left edge 14,000): 7,000-unit gap between two immovable override windows.
    f.markers = vec![
        marker(0x10, "West", [0.0, 0.0]),
        marker(0x11, "East", [21_000.0, 0.0]),
    ];
    let mut a = reference(0x100, MAIN, [10_500.0, 0.0], true, false);
    a.quests = vec!["MainQuest01".into()];
    f.exterior_refs.push(a);

    let mut cfg = anchor_config("");
    cfg.overrides = vec![
        Override {
            area: "West".into(),
            layer: Some("west.toml".into()),
            ..Override::default()
        },
        Override {
            area: "East".into(),
            layer: Some("east.toml".into()),
            ..Override::default()
        },
    ];
    let mut layers = BTreeMap::new();
    layers.insert(
        0,
        OverrideLayer {
            file: "west.toml".into(),
            exteriors: vec![("west".into(), "Main".into(), [0.0, 0.0], toml::Table::new())],
            ..OverrideLayer::default()
        },
    );
    layers.insert(
        1,
        OverrideLayer {
            file: "east.toml".into(),
            exteriors: vec![(
                "east".into(),
                "Main".into(),
                [21_000.0, 0.0],
                toml::Table::new(),
            )],
            ..OverrideLayer::default()
        },
    );
    let lim = Limits {
        first_map: 100,
        base_areas: BTreeSet::new(),
        window_side: real_side,
    };
    let p = run(&f, &cfg, &lim, &layers, &[]).unwrap();
    assert!(
        p.left_out.quest_anchors.is_empty(),
        "narrower anchor window should cover the gap: {:?}",
        p.left_out.quest_anchors
    );
    let narrow = p
        .maps
        .iter()
        .find(|m| m.window_side.is_some())
        .expect("a narrower gap-fitted anchor window");
    let w_side = narrow.window_side.unwrap();
    assert!(
        (4_000.0..real_side).contains(&w_side),
        "unexpected window_side {w_side}"
    );
    // Generated layer file carries valid readability.units_per_hex for the narrow window.
    let toml_text = world::layer_text(&p, &cfg, &layers).unwrap();
    let parsed: toml::Table = toml::from_str(&toml_text).unwrap();
    let maps = parsed["maps"].as_array().unwrap();
    let narrow_tbl = maps
        .iter()
        .find(|v| v.get("map").and_then(toml::Value::as_str) == Some(narrow.stem.as_str()))
        .unwrap();
    let uph = narrow_tbl
        .get("readability")
        .and_then(|r| r.get("units_per_hex"))
        .and_then(toml::Value::as_float)
        .expect("units_per_hex emitted on narrow anchor window");
    assert!(
        (20.0..70.0).contains(&uph),
        "unexpected units_per_hex {uph}"
    );
    assert!((uph * 200.0 - f64::from(w_side)).abs() < 1e-3);
}

#[test]
fn anchor_nudge_keeps_exterior_door_in_camera_margin() {
    // A movable marker window holds a teleport door comfortably inside the
    // camera-visible margin; a distant quest anchor sits in the gap between
    // this window and a fixed neighbour to the south. Nudging the marker
    // window south to swallow the anchor would push the teleport door into
    // the outer edge border (row 2, off-screen), so `nudge` must refuse and
    // leave the anchor to a narrower gap-fitted window instead.
    let side = 14_000.0f32;
    let mut f = WorldFacts {
        game: "test".into(),
        ..WorldFacts::default()
    };
    f.worlds.insert(
        MAIN.into(),
        WorldRow {
            form: MAIN.into(),
            editor_id: "Main".into(),
            name: Some("The Main".into()),
            map_cells: Some([[-20, 20], [20, -20]]),
            ..WorldRow::default()
        },
    );
    let marker = |n: u32, name: &str, at: [f32; 2]| MarkerRow {
        form: key(n),
        editor_id: Some(format!("{name}Marker")),
        name: Some(name.into()),
        world: MAIN.into(),
        at,
        ..MarkerRow::default()
    };
    f.markers = vec![
        marker(0x10, "Substation", [0.0, 0.0]),
        marker(0x20, "SouthPlant", [0.0, -21_000.0]),
    ];
    let door_at = [0.0f32, 3_000.0];
    let mut door = reference(0x50, MAIN, door_at, false, false);
    door.door = true;
    f.exterior_refs.push(door);
    let mut anchor = reference(0x100, MAIN, [0.0, -10_500.0], true, false);
    anchor.quests = vec!["MainQuest01".into()];
    f.exterior_refs.push(anchor);

    let mut cfg = anchor_config("");
    cfg.start = Some("Substation".into());
    cfg.overrides = vec![Override {
        area: "SouthPlant".into(),
        layer: Some("south.toml".into()),
        ..Override::default()
    }];
    let mut layers = BTreeMap::new();
    layers.insert(
        0,
        OverrideLayer {
            file: "south.toml".into(),
            exteriors: vec![(
                "south".into(),
                "Main".into(),
                [0.0, -21_000.0],
                toml::Table::new(),
            )],
            ..OverrideLayer::default()
        },
    );
    let lim = Limits {
        first_map: 100,
        base_areas: BTreeSet::new(),
        window_side: side,
    };
    let p = run(&f, &cfg, &lim, &layers, &[]).unwrap();
    assert!(
        p.left_out.quest_anchors.is_empty(),
        "narrower anchor window should cover the anchor: {:?}",
        p.left_out.quest_anchors
    );
    let sub = p
        .maps
        .iter()
        .find(|m| m.stem.starts_with("substat"))
        .expect("substation exterior map");
    let c = sub.centre.expect("exterior centre");
    let s = sub.window_side.unwrap_or(side);
    let max_offset = s * (0.5 - world::partition::DOOR_KEEP_SHARE);
    assert!(
        (door_at[0] - c[0]).abs() <= max_offset && (door_at[1] - c[1]).abs() <= max_offset,
        "door {door_at:?} pushed past camera margin of substation centre {c:?} (side {s})"
    );
}

#[test]
fn override_hub_and_backdrop_propagate_into_world_layer_text_and_gate_off_in_logic_only() {
    let mut f = facts();
    // Give TownB (Beta Town) a second override with hub = true + render_target = "backdrop"
    // and force its kind to Hub so world::layer_text emits per-map hub + hub_options.
    let mut c = config();
    c.overrides = vec![Override {
        area: "TownBMarker".into(),
        kind: Some(Kind::Hub),
        layer: Some("beta-hub.layer.toml".into()),
        ..Override::default()
    }];
    let mut ext_tbl = toml::Table::new();
    ext_tbl.insert(
        "render_target".into(),
        toml::Value::String("backdrop".into()),
    );
    ext_tbl.insert("loot".into(), toml::Value::Boolean(true));
    let mut int_tbl = ext_tbl.clone();
    int_tbl.insert("wire".into(), toml::Value::Boolean(true));
    let mut hub_opts = toml::Table::new();
    hub_opts.insert("exterior".into(), toml::Value::String("vignette".into()));
    let layer = OverrideLayer {
        file: "beta-hub.layer.toml".into(),
        hub: true,
        hub_options: Some(hub_opts),
        render_target: Some(toml::Value::String("backdrop".into())),
        exteriors: vec![("betahub".into(), "Main".into(), [20500.0, 0.0], ext_tbl)],
        interiors: vec![("hall".into(), "BetaHall".into(), int_tbl)],
        ..OverrideLayer::default()
    };
    let layers: BTreeMap<usize, OverrideLayer> = [(0usize, layer)].into_iter().collect();
    // Add an interior cell for BetaHall so the override interior is placed.
    f.interiors.insert(
        key(0x500),
        InteriorRow {
            form: key(0x500),
            editor_id: Some("BetaHall".into()),
            name: Some("Beta Hall".into()),
            ..InteriorRow::default()
        },
    );
    let p = run(&f, &c, &limits(), &layers, &[]).unwrap();
    let text = world::layer_text(&p, &c, &layers).unwrap();
    let parsed: toml::Table = toml::from_str(&text).unwrap();
    let maps = parsed["maps"].as_array().unwrap();
    let beta_ext = maps
        .iter()
        .find(|m| m.get("map").and_then(toml::Value::as_str) == Some("betahub"))
        .expect("betahub exterior map");
    assert_eq!(
        beta_ext.get("hub").and_then(toml::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        beta_ext
            .get("hub_options")
            .and_then(|v| v.get("exterior"))
            .and_then(toml::Value::as_str),
        Some("vignette")
    );
    assert_eq!(
        beta_ext.get("render_target").and_then(toml::Value::as_str),
        Some("backdrop")
    );
    // Open area (TownA) must NOT receive hub = true.
    let alpha_ext = maps
        .iter()
        .find(|m| {
            m.get("map").and_then(toml::Value::as_str) != Some("betahub")
                && m.get("interior").is_none()
        })
        .expect("non-hub exterior map");
    assert!(alpha_ext.get("hub").is_none());

    // Write world-plan.json to a temp dir and parse through LayerSpec::from_toml_in:
    // the base slice for `--logic-only` must strip render_target = "backdrop" while
    // retaining `hub = true` on the parsed LayerMap for rendered mode.
    let dir = std::env::temp_dir().join(format!("mf-world-hub-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(world::PLAN_FILE),
        serde_json::to_string(&p).unwrap(),
    )
    .unwrap();
    let spec = mojave_convert::layer::LayerSpec::from_toml(&text, &dir).unwrap();
    let beta_map = spec
        .maps
        .iter()
        .find(|m| m.slice.map_stem() == "betahub")
        .expect("parsed betahub LayerMap");
    assert!(beta_map.hub, "per-map hub = true should parse on LayerMap");
    assert_eq!(
        beta_map.slice.render_target, None,
        "logic-only base slice of a world layer must not carry render_target = backdrop"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "real-install smoke check: set MF_FNV_DATA, MF_FO3_DATA, MF_F2_DIR, MF_SLIDES_SMOKE_OUT"]
fn real_install_slides_and_portraits_smoke() {
    use mojave_convert::world::slides::{
        DEFAULT_PORTRAIT_SIZE, PORTRAIT_STEMS, SLIDE_SIZE, SlideEntry, SlidesManifest,
        TextureSource, build_premade_portraits_into_layer, build_slides_into_layer,
    };
    use vault_formats::frm::FrmArchive;
    use vault_formats::{Palette, Vfs};

    let out = std::path::PathBuf::from(
        std::env::var("MF_SLIDES_SMOKE_OUT").expect("MF_SLIDES_SMOKE_OUT"),
    );
    std::fs::create_dir_all(&out).unwrap();
    let f2 = std::path::PathBuf::from(std::env::var("MF_F2_DIR").expect("MF_F2_DIR"));
    let master = vault_formats::Dat2Archive::open(f2.join("master.dat")).unwrap();
    let pal_bytes = master.read("color.pal").unwrap();
    let f2_pal = Palette::parse(&pal_bytes).unwrap();
    let f2_map = quantize::PaletteMap::new(&f2_pal);

    if let Ok(fnv_data) = std::env::var("MF_FNV_DATA") {
        let src = TextureSource::open(std::path::Path::new(&fnv_data)).unwrap();
        let manifest = SlidesManifest {
            slides: vec![
                SlideEntry {
                    stem: "nvs001".into(),
                    narration: Some("nvn001".into()),
                    source_texture: Some(r"textures\clutter\endslidestart\endscrn_gs01.dds".into()),
                    ..SlideEntry::default()
                },
                SlideEntry {
                    stem: "nvs002".into(),
                    narration: Some("nvn002".into()),
                    source_texture: Some(r"textures\interface\endgame\endscrn_ar01.dds".into()),
                    ..SlideEntry::default()
                },
                SlideEntry {
                    stem: "nvs003".into(),
                    narration: Some("nvn003".into()),
                    source_texture: Some(r"textures\interface\endgame\endscrn_cr01.dds".into()),
                    ..SlideEntry::default()
                },
            ],
        };
        let mut layer = emit::ModLayer::new("fnv-slides", "FNV Slides", "0.1.0").unwrap();
        let srep = build_slides_into_layer(&src, &manifest, &mut layer).unwrap();
        assert_eq!(
            srep.from_texture, 3,
            "expected 3 real FNV DDS slides: {srep:?}"
        );
        let prep = build_premade_portraits_into_layer(
            Some(&src),
            &f2_map,
            DEFAULT_PORTRAIT_SIZE,
            &mut layer,
        )
        .unwrap();
        assert_eq!(
            prep.from_texture, 3,
            "expected 3 real FNV portraits: {prep:?}"
        );
        for stem in ["nvs001", "nvs002", "nvs003"] {
            let frm_b = layer
                .files()
                .get(&format!("art/intrface/{stem}.frm"))
                .unwrap();
            let pal_b = layer
                .files()
                .get(&format!("art/intrface/{stem}.pal"))
                .unwrap();
            let frm = FrmArchive::parse(frm_b).unwrap();
            let pal = Palette::parse(pal_b).unwrap();
            let frame = frm.frame(0, 0).unwrap();
            assert_eq!((frame.width, frame.height), (SLIDE_SIZE[0], SLIDE_SIZE[1]));
            let rgba = quantize::to_rgba(frame.pixels(), &pal);
            let png =
                foundry_gallery::encode_png(&rgba, u32::from(frame.width), u32::from(frame.height))
                    .unwrap();
            std::fs::write(out.join(format!("{stem}.png")), png).unwrap();
            std::fs::write(out.join(format!("{stem}.frm")), frm_b).unwrap();
            std::fs::write(out.join(format!("{stem}.pal")), pal_b).unwrap();
        }
        for stem in PORTRAIT_STEMS {
            let frm_b = layer
                .files()
                .get(&format!("art/intrface/{stem}.frm"))
                .unwrap();
            let frm = FrmArchive::parse(frm_b).unwrap();
            let frame = frm.frame(0, 0).unwrap();
            assert_eq!(
                (frame.width, frame.height),
                (DEFAULT_PORTRAIT_SIZE[0], DEFAULT_PORTRAIT_SIZE[1])
            );
            let rgba = quantize::to_rgba(frame.pixels(), &f2_pal);
            let png =
                foundry_gallery::encode_png(&rgba, u32::from(frame.width), u32::from(frame.height))
                    .unwrap();
            std::fs::write(out.join(format!("fnv-{stem}.png")), png).unwrap();
        }
    }

    if let Ok(fo3_data) = std::env::var("MF_FO3_DATA") {
        let src = TextureSource::open(std::path::Path::new(&fo3_data)).unwrap();
        let manifest = SlidesManifest {
            slides: vec![SlideEntry {
                stem: "f3s001".into(),
                narration: Some("f3n001".into()),
                source_video: Some("Video/B01.bik".into()),
                ..SlideEntry::default()
            }],
        };
        let mut layer = emit::ModLayer::new("fo3-slides", "FO3 Slides", "0.1.0").unwrap();
        let srep = build_slides_into_layer(&src, &manifest, &mut layer).unwrap();
        assert_eq!(srep.from_video + srep.placeholders, 1);
        let prep = build_premade_portraits_into_layer(
            Some(&src),
            &f2_map,
            DEFAULT_PORTRAIT_SIZE,
            &mut layer,
        )
        .unwrap();
        assert_eq!(
            prep.from_texture, 3,
            "expected 3 real FO3 portraits: {prep:?}"
        );
        let frm_b = layer.files().get("art/intrface/f3s001.frm").unwrap();
        let pal_b = layer.files().get("art/intrface/f3s001.pal").unwrap();
        let frm = FrmArchive::parse(frm_b).unwrap();
        let pal = Palette::parse(pal_b).unwrap();
        let frame = frm.frame(0, 0).unwrap();
        let rgba = quantize::to_rgba(frame.pixels(), &pal);
        let png =
            foundry_gallery::encode_png(&rgba, u32::from(frame.width), u32::from(frame.height))
                .unwrap();
        std::fs::write(out.join("f3s001.png"), png).unwrap();
        for stem in PORTRAIT_STEMS {
            let frm_b = layer
                .files()
                .get(&format!("art/intrface/{stem}.frm"))
                .unwrap();
            let frm = FrmArchive::parse(frm_b).unwrap();
            let frame = frm.frame(0, 0).unwrap();
            let rgba = quantize::to_rgba(frame.pixels(), &f2_pal);
            let png =
                foundry_gallery::encode_png(&rgba, u32::from(frame.width), u32::from(frame.height))
                    .unwrap();
            std::fs::write(out.join(format!("fo3-{stem}.png")), png).unwrap();
        }
    }
}

#[test]
#[ignore = "real-install 118-slide stress check: set MOJAVE_FNV_DATA (or MF_FNV_DATA) and MOJAVE_FO3_DATA (or MF_FO3_DATA)"]
fn real_install_all_endgame_slides_stress() {
    use mojave_convert::world::slides::{
        PALETTE_BYTES, SLIDE_SIZE, SlideEntry, SlidesManifest, TextureSource, build_slides_files,
    };
    use std::time::Instant;
    use vault_formats::Palette;
    use vault_formats::frm::FrmArchive;

    let env_or = |a: &str, b: &str| std::env::var(a).or_else(|_| std::env::var(b)).ok();

    let mut checked_any = false;

    if let Some(fnv_data) = env_or("MOJAVE_FNV_DATA", "MF_FNV_DATA") {
        checked_any = true;
        let t0 = Instant::now();
        let src = TextureSource::open(std::path::Path::new(&fnv_data)).unwrap();
        let paths = src.matching_archive_paths(|p| {
            p.ends_with(".dds")
                && p.rsplit('\\')
                    .next()
                    .is_some_and(|name| name.starts_with("endscrn_"))
        });
        assert!(
            paths.len() >= 87,
            "expected at least 87 FNV endscrn_*.dds textures, found {}",
            paths.len()
        );
        let manifest = SlidesManifest {
            slides: paths
                .iter()
                .enumerate()
                .map(|(i, p)| SlideEntry {
                    stem: format!("nvs{:05}", i + 1),
                    source_texture: Some(p.clone()),
                    ..SlideEntry::default()
                })
                .collect(),
        };
        let (files, report) = build_slides_files(&src, &manifest).unwrap();
        assert_eq!(
            report.placeholders, 0,
            "unexpected FNV placeholders: {report:?}"
        );
        assert_eq!(report.from_texture, paths.len());
        assert_eq!(files.len(), paths.len() * 2);
        for entry in &manifest.slides {
            let frm_b = files
                .get(&format!("art/intrface/{}.frm", entry.stem))
                .expect("FNV slide .frm present");
            let pal_b = files
                .get(&format!("art/intrface/{}.pal", entry.stem))
                .expect("FNV slide .pal present");
            assert_eq!(pal_b.len(), PALETTE_BYTES);
            let _ = Palette::parse(pal_b).expect("FNV slide .pal parses");
            let frm = FrmArchive::parse(frm_b).expect("FNV slide .frm parses");
            let frame = frm.frame(0, 0).expect("frame 0 present");
            assert_eq!((frame.width, frame.height), (SLIDE_SIZE[0], SLIDE_SIZE[1]));
        }
        eprintln!(
            "FNV endgame slides stress PASS: {}/{} DDS slides encoded & validated in {:.2}s",
            report.from_texture,
            paths.len(),
            t0.elapsed().as_secs_f64()
        );
    }

    if let Some(fo3_data) = env_or("MOJAVE_FO3_DATA", "MF_FO3_DATA") {
        checked_any = true;
        let t0 = Instant::now();
        let data_path = std::path::Path::new(&fo3_data);
        let src = TextureSource::open(data_path).unwrap();
        let video_dir = data_path.join("Video");
        let mut videos: Vec<String> = std::fs::read_dir(&video_dir)
            .expect("FO3 Data/Video readable")
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let lower = name.to_ascii_lowercase();
                let stem = lower.strip_suffix(".bik")?;
                if stem.len() == 3
                    && stem.starts_with('b')
                    && stem[1..].bytes().all(|b| b.is_ascii_digit())
                {
                    Some(format!("Video/{name}"))
                } else {
                    None
                }
            })
            .collect();
        videos.sort();
        assert_eq!(
            videos.len(),
            29,
            "expected 29 FO3 B01..B29 .bik videos, found {}: {videos:?}",
            videos.len()
        );
        let manifest = SlidesManifest {
            slides: videos
                .iter()
                .enumerate()
                .map(|(i, v)| SlideEntry {
                    stem: format!("f3b{:05}", i + 1),
                    source_video: Some(v.clone()),
                    ..SlideEntry::default()
                })
                .collect(),
        };
        let (files, report) = build_slides_files(&src, &manifest).unwrap();
        let ffmpeg_available = std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success());
        if ffmpeg_available {
            assert_eq!(
                report.from_video, 29,
                "expected 29 FO3 Bink frames decoded via ffmpeg: {report:?}"
            );
            assert_eq!(report.placeholders, 0);
        } else {
            assert_eq!(report.from_video + report.placeholders, 29);
        }
        assert_eq!(files.len(), videos.len() * 2);
        for entry in &manifest.slides {
            let frm_b = files
                .get(&format!("art/intrface/{}.frm", entry.stem))
                .expect("FO3 slide .frm present");
            let pal_b = files
                .get(&format!("art/intrface/{}.pal", entry.stem))
                .expect("FO3 slide .pal present");
            assert_eq!(pal_b.len(), PALETTE_BYTES);
            let _ = Palette::parse(pal_b).expect("FO3 slide .pal parses");
            let frm = FrmArchive::parse(frm_b).expect("FO3 slide .frm parses");
            let frame = frm.frame(0, 0).expect("frame 0 present");
            assert_eq!((frame.width, frame.height), (SLIDE_SIZE[0], SLIDE_SIZE[1]));
        }
        eprintln!(
            "FO3 endgame slides stress PASS: {} video / {} placeholder slides encoded & validated in {:.2}s",
            report.from_video,
            report.placeholders,
            t0.elapsed().as_secs_f64()
        );
    }

    assert!(
        checked_any,
        "set MOJAVE_FNV_DATA and/or MOJAVE_FO3_DATA before running this stress test"
    );
}

#[test]
fn complete_hd_worldmap_mod_bundles_tiles_and_validated_regional_worldmap_txt() {
    use fnv_esm::{AiData, Creature, MapData, Npc, World, sigs};
    use mojave_convert::audit_story::load::{Loaded, Placed};
    use mojave_convert::placements::{PlacedKind, PlacedRef, PlacementIndex};
    use mojave_convert::world::encounters::EncounterGridOptions;
    use mojave_convert::world::hd_worldmap::{
        HdWorldMapOptions, OptionalEncountersInput, TILE_HEIGHT, TILE_WIDTH,
        build_complete_hd_worldmap_mod_from_rgba,
    };
    use vault_formats::Palette;
    use vault_formats::fallout2::maps::MapsTable;
    use vault_formats::fallout2::text::Diagnostics;
    use vault_formats::fallout2::worldmap::WorldmapTable;
    use vault_formats::frm::FrmArchive;

    let mut loaded = Loaded {
        plugin: "test.esm".into(),
        ..Loaded::default()
    };
    let mut w = World::new(0x10, "TestWorld");
    w.map_data = Some(MapData {
        usable_width: 2048,
        usable_height: 2048,
        north_west: [-10, 10],
        south_east: [10, -10],
    });
    loaded.worlds.insert(0x10, w);

    let mut villager = Npc::new(0x100, "TownNpc", "Townsfolk");
    villager.ai = Some(AiData {
        aggression: AiData::UNAGGRESSIVE,
        ..AiData::default()
    });
    loaded.npcs.insert(0x100, villager);

    let mut beast = Creature::default();
    beast.common.editor_id = Some("WastelandBeast".into());
    beast.ai = Some(AiData {
        aggression: AiData::AGGRESSIVE,
        ..AiData::default()
    });
    loaded.creatures.insert(0x200, beast);
    loaded.editor_ids.insert(0x200, "WastelandBeast".into());

    let place = |form: u32, sig, base: Option<u32>, pos: [f32; 3], marker: bool| Placed {
        form,
        sig,
        base,
        cell: None,
        world: Some(0x10),
        position: pos,
        teleport: None,
        marker,
        enable_parent: None,
        disabled: false,
        name: None,
        lock: None,
    };
    loaded
        .placed
        .push(place(0x1000, sigs::REFR, None, [0.0, 0.0, 0.0], true));
    for i in 0..3 {
        loaded.placed.push(place(
            0x1010 + i,
            sigs::ACHR,
            Some(0x100),
            [150.0 * i as f32, 0.0, 0.0],
            false,
        ));
    }
    for i in 0..6 {
        loaded.placed.push(place(
            0x2000 + i,
            sigs::ACRE,
            Some(0x200),
            [-24_000.0 + 40.0 * i as f32, 24_000.0, 0.0],
            false,
        ));
    }

    let placements = PlacementIndex {
        placed: vec![PlacedRef {
            map: "wilds".into(),
            map_number: 150,
            elevation: 0,
            hex: 20100,
            pid: Some(0x0100_01e4),
            kind: PlacedKind::Critter,
            critter: true,
            base: Some(loaded.key(0x200).as_str().to_owned()),
            base_kind: Some("CREA".into()),
            hostile: true,
            ..PlacedRef::default()
        }],
        ..PlacementIndex::default()
    };

    let maps_txt = concat!(
        "[Map 000]\nmap_name=desert1\nlookup_name=Desert Encounter 1\n",
        "[Map 001]\nmap_name=mountn1\nlookup_name=Mountain Encounter 1\n",
        "[Map 002]\nmap_name=city1\nlookup_name=City Encounter 1\n",
    );

    let pal_bytes = quantize::fixture::synthetic_palette();
    let palette = Palette::parse(&pal_bytes).unwrap();
    let palette_map = quantize::PaletteMap::new(&palette);
    let src = vec![128u8; 64 * 64 * 4];
    let opts = HdWorldMapOptions {
        mod_id: "test-hd-wm-full".into(),
        mod_name: "Test Complete HD World Map".into(),
        ..HdWorldMapOptions::default()
    };
    let enc = OptionalEncountersInput {
        loaded: &loaded,
        main_worldspace: "TestWorld",
        placements: &placements,
        maps_txt: maps_txt.as_bytes(),
        palette_bytes: &pal_bytes,
        grid_options: EncounterGridOptions::default(),
        allow_family_fallback: true,
        build_biome_arenas: true,
    };

    let built = build_complete_hd_worldmap_mod_from_rgba(
        &src,
        64,
        64,
        &palette,
        &palette_map,
        &opts,
        None,
        None,
        Some(&enc),
    )
    .expect("complete optional HD world-map mod builds cleanly");

    assert_eq!(built.report.tiles, 20);
    assert_eq!(built.bound_actor_pids, 1);
    assert_eq!(built.arena_count, 3);
    assert!(built.encounter_stats.as_ref().unwrap().active_subtiles > 0);
    assert!(built.layer.files().contains_key("data/worldmap.txt"));
    assert!(built.layer.files().contains_key("data/maps.txt"));
    for stem in ["mfencdes", "mfencmnt", "mfenccty"] {
        assert!(
            built
                .layer
                .files()
                .contains_key(&format!("maps/{stem}.map"))
        );
        assert!(
            built
                .layer
                .files()
                .contains_key(&format!("maps/{stem}.bkd"))
        );
    }

    let out_dir =
        std::env::temp_dir().join(format!("mojave-complete-hd-wm-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    built.layer.write(&out_dir).expect("layer writes cleanly");
    assert!(out_dir.join("vault-mod.toml").is_file());
    for i in 0..20 {
        let frm_b = std::fs::read(out_dir.join(format!("art/intrface/wrldmp{i:02}.frm"))).unwrap();
        let frm = FrmArchive::parse(&frm_b).unwrap();
        let frame = frm.frame(0, 0).unwrap();
        assert_eq!((frame.width, frame.height), (TILE_WIDTH, TILE_HEIGHT));
        assert!(
            frame
                .pixels()
                .iter()
                .all(|&p| (1..=quantize::LAST_STATIC_INDEX).contains(&p))
        );
    }
    let wm_b = std::fs::read(out_dir.join("data/worldmap.txt")).unwrap();
    let maps_b = std::fs::read(out_dir.join("data/maps.txt")).unwrap();
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(&maps_b, &mut notes).unwrap();
    let table = WorldmapTable::parse(&wm_b, &maps, &mut notes).unwrap();
    assert!(notes.0.is_empty(), "expected 0 diagnostics: {:?}", notes.0);
    assert_eq!(table.world_size(), [1400, 1500]);
    assert_eq!(table.subtile([14, 15]).frequency, [0, 0, 0]);
    assert!((0..28).any(|c| (0..30).any(|r| table.subtile([c, r]).frequency[0] > 0)));
    let _ = std::fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "real-install complete HD worldmap + regional encounters: set MOJAVE_FO2_DIR, MOJAVE_FO3_DATA, MOJAVE_BASE_WORLD_OUT, MOJAVE_HD_WORLDMAP_OUT"]
fn real_install_complete_hd_worldmap_stacked_on_rendered_fo3() {
    use mojave_convert::placements::PlacementIndex;
    use mojave_convert::world::encounters::EncounterGridOptions;
    use mojave_convert::world::hd_worldmap::{
        HdWorldMapOptions, OptionalEncountersInput, build_complete_hd_worldmap_mod,
    };
    use vault_formats::{Palette, Vfs};

    let f2_dir = std::path::PathBuf::from(std::env::var("MOJAVE_FO2_DIR").expect("MOJAVE_FO2_DIR"));
    let fo3_data =
        std::path::PathBuf::from(std::env::var("MOJAVE_FO3_DATA").expect("MOJAVE_FO3_DATA"));
    let base_out = std::path::PathBuf::from(
        std::env::var("MOJAVE_BASE_WORLD_OUT").expect("MOJAVE_BASE_WORLD_OUT"),
    );
    let out_dir = std::path::PathBuf::from(
        std::env::var("MOJAVE_HD_WORLDMAP_OUT").expect("MOJAVE_HD_WORLDMAP_OUT"),
    );
    std::fs::create_dir_all(&out_dir).unwrap();

    let master = vault_formats::Dat2Archive::open(f2_dir.join("master.dat")).unwrap();
    let pal_bytes = master.read("color.pal").unwrap();
    let palette = Palette::parse(&pal_bytes).unwrap();
    let palette_map = quantize::PaletteMap::new(&palette);

    let esm_bytes = std::fs::read(fo3_data.join("Fallout3.esm")).unwrap();
    let loaded = mojave_convert::audit_story::load::load(&esm_bytes, "Fallout3.esm", 2).unwrap();
    let placements: PlacementIndex = serde_json::from_str(
        &std::fs::read_to_string(base_out.join("map-placements.json")).unwrap(),
    )
    .unwrap();
    let maps_txt = std::fs::read(base_out.join("mods/mojave/data/maps.txt")).unwrap();

    let opts = HdWorldMapOptions {
        mod_id: "fo3-hd-worldmap".into(),
        mod_name: "Capital Wasteland HD World Map & Encounters".into(),
        ..HdWorldMapOptions::default()
    };
    let enc = OptionalEncountersInput {
        loaded: &loaded,
        main_worldspace: "Wasteland",
        placements: &placements,
        maps_txt: &maps_txt,
        palette_bytes: &pal_bytes,
        grid_options: EncounterGridOptions::default(),
        allow_family_fallback: true,
        build_biome_arenas: true,
    };
    let built = build_complete_hd_worldmap_mod(
        &fo3_data,
        Some(r"Interface\Worldmap\Wasteland_1024_no_map.dds"),
        &palette,
        &palette_map,
        &opts,
        Some(&enc),
    )
    .expect("complete FO3 HD worldmap + encounters mod built");

    let mod_dir = out_dir.join("mods/fo3-hd-worldmap");
    built.layer.write(&mod_dir).unwrap();
    let stats = built.encounter_stats.unwrap();
    assert!(built.bound_actor_pids > 0);
    assert_eq!(built.arena_count, 3);
    assert!(stats.active_subtiles > 100);
    eprintln!(
        "Complete FO3 HD worldmap + encounters written to {}: tiles={} bound_pids={} active_subtiles={}/{} tables={}",
        mod_dir.display(),
        built.report.tiles,
        built.bound_actor_pids,
        stats.active_subtiles,
        stats.total_subtiles,
        stats.tables
    );
}

#[test]
#[ignore = "real-install manifest validation: set MOJAVE_SLIDES_MANIFEST and MOJAVE_GAME_DATA"]
fn real_install_validate_slides_manifest() {
    use mojave_convert::world::slides::{
        PALETTE_BYTES, PAN_SLIDE_SIZE, SLIDE_SIZE, SlidesManifest, TextureSource,
        build_slides_files,
    };
    use std::time::Instant;
    use vault_formats::Palette;
    use vault_formats::frm::FrmArchive;

    let manifest_path = std::path::PathBuf::from(
        std::env::var("MOJAVE_SLIDES_MANIFEST").expect("MOJAVE_SLIDES_MANIFEST"),
    );
    let data_dir =
        std::path::PathBuf::from(std::env::var("MOJAVE_GAME_DATA").expect("MOJAVE_GAME_DATA"));

    let t0 = Instant::now();
    let json = std::fs::read_to_string(&manifest_path).unwrap();
    let manifest = SlidesManifest::from_json_str(&json).expect("manifest parses cleanly");
    let src = TextureSource::open(&data_dir).unwrap();
    let (files, report) = build_slides_files(&src, &manifest).expect("slides build cleanly");

    let distinct: std::collections::BTreeMap<&str, i8> = manifest
        .slides
        .iter()
        .map(|s| (s.stem.as_str(), s.pan))
        .collect();
    assert_eq!(files.len(), distinct.len() * 2);
    for (stem, pan) in &distinct {
        let frm_b = files
            .get(&format!("art/intrface/{stem}.frm"))
            .expect("slide .frm present");
        let pal_b = files
            .get(&format!("art/intrface/{stem}.pal"))
            .expect("slide .pal present");
        assert_eq!(pal_b.len(), PALETTE_BYTES);
        let _ = Palette::parse(pal_b).expect("slide .pal parses");
        let frm = FrmArchive::parse(frm_b).expect("slide .frm parses");
        let frame = frm.frame(0, 0).expect("frame 0 present");
        let want = if *pan != 0 {
            PAN_SLIDE_SIZE
        } else {
            SLIDE_SIZE
        };
        assert_eq!((frame.width, frame.height), (want[0], want[1]));
    }
    eprintln!(
        "Slides manifest validation PASS ({}): entries={} distinct_stems={} from_texture={} from_video={} placeholders={} files={} in {:.2}s",
        manifest_path.display(),
        manifest.slides.len(),
        distinct.len(),
        report.from_texture,
        report.from_video,
        report.placeholders,
        files.len(),
        t0.elapsed().as_secs_f64()
    );
}

#[test]
fn slides_populate_mod_dir_reads_sim_cache_manifest_and_writes_slides_and_portraits() {
    use mojave_convert::world::slides::{
        DEFAULT_PORTRAIT_SIZE, PALETTE_BYTES, PAN_SLIDE_SIZE, PORTRAIT_STEMS,
        SIM_SLIDES_MANIFEST_REL, SLIDE_SIZE, populate_mod_dir_from_manifest,
    };
    use vault_formats::Palette;
    use vault_formats::frm::FrmArchive;

    let base = std::env::temp_dir().join(format!("mojave-slides-cli-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let data_dir = base.join("Data");
    let out_dir = base.join("out");
    let mod_dir = out_dir.join("mods/mojave");
    let manifest_path = out_dir.join(SIM_SLIDES_MANIFEST_REL);
    std::fs::create_dir_all(data_dir.join("textures/endgame")).unwrap();
    std::fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();

    // Two synthetic DDS textures (normal 640x480 and wide pan 1280x480).
    let mut rgba = Vec::with_capacity(64 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..64u32 {
            rgba.extend_from_slice(&[((x * 4) as u8), ((y * 8) as u8), 160, 255]);
        }
    }
    let dds_bytes =
        dds::fixture::encode_uncompressed(64, 32, &rgba, dds::fixture::UncompressedLayout::Rgba8);
    std::fs::write(data_dir.join("textures/endgame/slide_a.dds"), &dds_bytes).unwrap();
    std::fs::write(data_dir.join("textures/endgame/slide_pan.dds"), &dds_bytes).unwrap();

    // Schema matching `<out>/cache/sim/endgame-slides.json` with extra writer fields.
    let manifest_json = r#"{
        "game": "fnv",
        "note": "synthetic test manifest",
        "slides": [
            {
                "stem": "nvs001",
                "narration": "nvn001",
                "source_texture": "textures/endgame/slide_a.dds",
                "voice_files": ["sound/voice/test/line1.ogg"],
                "pan": 0,
                "slot": "slot_a",
                "info": "0x001",
                "conditions": [],
                "global": "MF_END_A",
                "order": 1
            },
            {
                "stem": "nvs001",
                "narration": "nvn001",
                "source_texture": "textures/endgame/slide_a.dds",
                "voice_files": ["sound/voice/test/line2.ogg"],
                "pan": 0,
                "slot": "slot_a_alt"
            },
            {
                "stem": "nvs002",
                "narration": "nvn002",
                "source_texture": "textures/endgame/slide_pan.dds",
                "voice_files": ["sound/voice/test/line3.ogg"],
                "pan": 1
            },
            {
                "stem": "nvsintro",
                "narration": null,
                "source_texture": null,
                "voice_files": [],
                "pan": 0
            }
        ]
    }"#;
    std::fs::write(&manifest_path, manifest_json).unwrap();

    let pal_bytes = quantize::fixture::synthetic_palette();
    let summary = populate_mod_dir_from_manifest(
        &data_dir,
        &manifest_path,
        &mod_dir,
        Some(&pal_bytes),
        DEFAULT_PORTRAIT_SIZE,
    )
    .expect("populate_mod_dir_from_manifest succeeds");

    assert_eq!(summary.manifest_entries, 4);
    assert_eq!(summary.distinct_stems, 3);
    assert_eq!(summary.slides_report.from_texture, 2);
    assert_eq!(summary.slides_report.from_video, 0);
    assert_eq!(summary.slides_report.placeholders, 1);
    assert_eq!(summary.narration_stems_deferred, 2);
    assert_eq!(summary.narration_report.requested, 2);
    assert_eq!(summary.narration_report.missing, 2);
    let portraits = summary.portraits_report.expect("portraits written");
    assert_eq!(portraits.from_texture + portraits.fallback, 3);

    for (stem, want_size) in [
        ("nvs001", SLIDE_SIZE),
        ("nvs002", PAN_SLIDE_SIZE),
        ("nvsintro", SLIDE_SIZE),
    ] {
        let frm_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.frm"))).unwrap();
        let pal_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.pal"))).unwrap();
        assert_eq!(pal_b.len(), PALETTE_BYTES);
        let _ = Palette::parse(&pal_b).unwrap();
        let frm = FrmArchive::parse(&frm_b).unwrap();
        let frame = frm.frame(0, 0).unwrap();
        assert_eq!((frame.width, frame.height), (want_size[0], want_size[1]));
    }
    for stem in PORTRAIT_STEMS {
        let frm_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.frm"))).unwrap();
        let frm = FrmArchive::parse(&frm_b).unwrap();
        let frame = frm.frame(0, 0).unwrap();
        assert_eq!(
            (frame.width, frame.height),
            (DEFAULT_PORTRAIT_SIZE[0], DEFAULT_PORTRAIT_SIZE[1])
        );
    }

    // Without color.pal, portraits are skipped cleanly.
    let mod_dir_no_p = out_dir.join("mods/mojave_no_portraits");
    let summary_no_p = populate_mod_dir_from_manifest(
        &data_dir,
        &manifest_path,
        &mod_dir_no_p,
        None,
        DEFAULT_PORTRAIT_SIZE,
    )
    .expect("slides without portraits succeed");
    assert!(summary_no_p.portraits_report.is_none());
    assert!(!mod_dir_no_p.join("art/intrface/combat.frm").exists());
    assert!(mod_dir_no_p.join("art/intrface/nvs001.frm").is_file());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
#[ignore = "real-install VoiceSource check: set MOJAVE_FNV_DATA, MOJAVE_FNV_SLIDES_MANIFEST, and/or MOJAVE_FO3_DATA"]
fn real_install_voice_source_resolves_fnv_and_fo3() {
    use mojave_convert::world::slides::{SlidesManifest, VoiceSource};

    let mut checked = false;
    if let (Ok(fnv_data), Ok(manifest_path)) = (
        std::env::var("MOJAVE_FNV_DATA"),
        std::env::var("MOJAVE_FNV_SLIDES_MANIFEST"),
    ) {
        checked = true;
        let voice = VoiceSource::open(std::path::Path::new(&fnv_data)).unwrap();
        assert!(voice.archive_count() >= 1);
        assert!(voice.indexed_forms() > 10_000);
        let text = std::fs::read_to_string(&manifest_path).unwrap();
        let manifest = SlidesManifest::from_json_str(&text).unwrap();
        let mut total_clips = 0usize;
        let mut matched_rows = 0usize;
        for entry in &manifest.slides {
            let Some(info) = entry.info.as_deref() else {
                continue;
            };
            let clips = voice.resolve_info(info, None, true);
            assert!(
                !clips.is_empty(),
                "expected voice clips for {} ({info})",
                entry.stem
            );
            if !entry.voice_files.is_empty() {
                let mut got: Vec<String> = clips.iter().map(|c| c.ogg_path.clone()).collect();
                let mut want: Vec<String> = entry
                    .voice_files
                    .iter()
                    .map(|p| p.replace('\\', "/").to_ascii_lowercase())
                    .collect();
                got.sort();
                want.sort();
                assert_eq!(got, want, "mismatch for {} ({info})", entry.stem);
            }
            if matched_rows == 0 {
                let bytes = voice.read_ogg(&clips[0]).unwrap();
                assert!(bytes.starts_with(b"OggS"), "first voice clip must be OggS");
            }
            matched_rows += 1;
            total_clips += clips.len();
        }
        eprintln!(
            "FNV VoiceSource PASS: matched_rows={matched_rows} total_clips={total_clips} indexed_forms={}",
            voice.indexed_forms()
        );
    }

    if let Ok(fo3_data) = std::env::var("MOJAVE_FO3_DATA") {
        checked = true;
        let voice = VoiceSource::open(std::path::Path::new(&fo3_data)).unwrap();
        assert!(
            voice.archive_count() >= 2,
            "FO3 should open both Voices.bsa and MenuVoices.bsa"
        );
        assert!(
            voice.indexed_forms() > 20_000,
            "FO3 should index >20,000 voice forms, got {}",
            voice.indexed_forms()
        );
        eprintln!(
            "FO3 VoiceSource PASS: archives={} indexed_forms={}",
            voice.archive_count(),
            voice.indexed_forms()
        );
    }

    assert!(
        checked,
        "set MOJAVE_FNV_DATA + MOJAVE_FNV_SLIDES_MANIFEST and/or MOJAVE_FO3_DATA"
    );
}

#[test]
fn overland_2x2_grid_registers_reciprocal_spec025_seamless_edges_and_valid_maps_txt() {
    use mojave_convert::world::overland::{
        OverlandOptions, build_overland_layer, parse_grid, tile_stem, update_load_order,
    };
    use vault_formats::fallout2::maps::MapsTable;
    use vault_formats::fallout2::text::Diagnostics;
    use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
    use vault_formats::mod_manifest::ModManifest;
    use vault_formats::{GameProfile, Palette};

    assert_eq!(parse_grid("2x2").unwrap(), [2, 2]);
    assert!(parse_grid("0x2").is_err());

    let pal_bytes = quantize::fixture::synthetic_palette();
    let palette = Palette::parse(&pal_bytes).unwrap();
    let palette_map = quantize::PaletteMap::new(&palette);

    let f2_maps_txt = b"[Map 000]\n\
lookup_name=Desert Encounter 1\n\
map_name=desert1\n\
music=07desert\n\
ambient_sfx=desert:100\n\
saved=No\n\
dead_bodies_age=No\n";

    let base = std::env::temp_dir().join(format!("mojave-overland-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let world_out = base.join("world");
    std::fs::create_dir_all(world_out.join("mods/mojave/data")).unwrap();
    std::fs::create_dir_all(world_out.join("mods/mojave/maps")).unwrap();

    // Base world defines [Map 066] and a real Partition-schema world-plan.json
    // (where PlannedMap::area is an integer index into Partition::areas).
    let base_layer_maps = format!(
        "{}\n[Map 066]\nlookup_name=Test Hub\nmap_name=testhub\nmusic=07desert\nambient_sfx=desert:100\nsaved=Yes\ndead_bodies_age=Yes\n",
        std::str::from_utf8(f2_maps_txt).unwrap()
    );
    std::fs::write(
        world_out.join("mods/mojave/data/maps.txt"),
        &base_layer_maps,
    )
    .unwrap();
    let plan_json = serde_json::json!({
        "areas": [
            { "name": "Test Hub Area", "editor_id": "TestHubMarker" }
        ],
        "maps": [
            {
                "stem": "testhub",
                "area": 0,
                "worldspace": "WastelandNV",
                "centre": [1200.0, -800.0],
                "label": "Test Hub"
            }
        ]
    });
    std::fs::write(
        world_out.join("world-plan.json"),
        serde_json::to_string_pretty(&plan_json).unwrap(),
    )
    .unwrap();

    let opts = OverlandOptions {
        grid: [2, 2],
        around_area: Some("Test Hub".into()),
        logic_only: false,
        world_out: Some(world_out.clone()),
        mod_id: "fnv-overland".into(),
        mod_name: "Test Seamless Overland".into(),
        ..OverlandOptions::default()
    };

    let built = build_overland_layer(
        mir::GameVariant::FalloutNewVegas,
        None,
        &pal_bytes,
        &palette_map,
        f2_maps_txt,
        &opts,
    )
    .expect("build_overland_layer succeeds");

    assert_eq!(built.report.grid, [2, 2]);
    assert_eq!(built.report.tiles.len(), 4);
    assert_eq!(built.report.first_map_number, 67);
    assert_eq!(built.report.seamless_edges, 8);
    assert_eq!(built.report.linked_locations, 1);
    assert_eq!(built.report.painted_backdrops, 4);

    let out_mod = world_out.join("mods/fnv-overland");
    built.layer.write(&out_mod).expect("write overland layer");

    // Manifest parses via vault_formats with 8 reciprocal [[seamless_edges]] rows.
    let manifest_text = std::fs::read_to_string(out_mod.join("vault-mod.toml")).unwrap();
    let manifest = ModManifest::parse(&manifest_text).expect("manifest parses");
    assert_eq!(manifest.seamless_edges.len(), 8);

    // data/maps.txt parses with zero diagnostics and preserves base map 66 plus 67..=70.
    let maps_bytes = std::fs::read(out_mod.join("data/maps.txt")).unwrap();
    let mut notes = Diagnostics::default();
    let table = MapsTable::parse(&maps_bytes, &mut notes).expect("maps.txt parses");
    assert!(notes.0.is_empty(), "expected zero maps.txt diagnostics");
    let numbers: BTreeSet<u32> = table.records().map(|r| r.number).collect();
    for want in 66..=70 {
        assert!(numbers.contains(&want), "missing map {want} in maps.txt");
    }

    // Each tile has valid .map, .bkd, SPEC-025 to_hex==0 exit strips, and one tile links map 66.
    let mut total_location_exits = 0usize;
    for gy in 0..2 {
        for gx in 0..2 {
            let stem = tile_stem(gx, gy);
            assert!(
                out_mod.join(format!("maps/{stem}.bkd")).is_file(),
                "missing backdrop maps/{stem}.bkd"
            );
            let bytes = std::fs::read(out_mod.join(format!("maps/{stem}.map"))).unwrap();
            let parsed =
                MapFile::parse_for(&bytes, &emit::ProtoSet::new(), GameProfile::Fallout2).unwrap();
            let mut seamless_exits = 0usize;
            for obj in &parsed.objects.elevations[0] {
                if let ObjectState::Other {
                    detail: ObjectDetail::ExitGrid { map, hex, .. },
                    ..
                } = &obj.state
                {
                    if *hex == 0 && (67..=70).contains(map) {
                        seamless_exits += 1;
                    } else if *map == 66 {
                        total_location_exits += 1;
                    }
                }
            }
            assert!(
                seamless_exits >= 200,
                "tile {stem} should stamp two joined cardinal exit strips, got {seamless_exits}"
            );
        }
    }
    assert!(
        total_location_exits >= 1,
        "expected at least one exit grid linking testhub (map 66)"
    );

    // load_order.toml appends without duplicating existing layers.
    std::fs::write(
        world_out.join("load_order.toml"),
        "layers = [\"mods/mojave\", \"mods/fnv-hd-worldmap\"]\n",
    )
    .unwrap();
    let lo_path = update_load_order(&world_out, "mods/fnv-overland").unwrap();
    let lo_path2 = update_load_order(&world_out, "mods/fnv-overland").unwrap();
    assert_eq!(lo_path, lo_path2);
    let lo_text = std::fs::read_to_string(&lo_path).unwrap();
    assert!(lo_text.contains("\"mods/mojave\", \"mods/fnv-hd-worldmap\", \"mods/fnv-overland\""));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn skip_interiors_globs_exclude_matching_test_cells_only() {
    let mut f = facts();
    // Add synthetic dev-test interiors and a playable interior that happens to
    // contain "test" in the middle of its name (must NOT be skipped by prefix
    // globs).
    f.interiors
        .insert(key(0x901), interior(0x901, "Pack01TestSandbox", 10));
    f.interiors
        .insert(key(0x902), interior(0x902, "Pack01CorpseDump", 10));
    f.interiors
        .insert(key(0x903), interior(0x903, "SiteNuclearTestShack", 10));
    for id in [0x901u32, 0x902, 0x903] {
        f.clusters.push(ClusterRow {
            root: key(id),
            cells: vec![key(id)],
            exits: Vec::new(),
            anchor_world: None,
            anchor_marker: None,
        });
    }

    let mut cfg = config();
    cfg.skip_interiors = vec!["pack01test*".into(), "pack01corpsedump".into()];

    let p = run(&f, &cfg, &limits(), &BTreeMap::new(), &[]).unwrap();
    let built_interiors: BTreeSet<&str> = p
        .maps
        .iter()
        .filter_map(|m| m.interior_editor_id.as_deref())
        .collect();
    assert!(
        !built_interiors.contains("Pack01TestSandbox"),
        "wildcard skip_interiors must exclude Pack01TestSandbox"
    );
    assert!(
        !built_interiors.contains("Pack01CorpseDump"),
        "exact skip_interiors must exclude Pack01CorpseDump"
    );
    assert!(
        built_interiors.contains("SiteNuclearTestShack"),
        "playable interior must remain built"
    );
    assert!(
        p.left_out
            .interiors
            .iter()
            .any(|(w, r)| w.contains("Pack01TestSandbox") && r == "skip_interiors"),
        "left_out must record Pack01TestSandbox as skip_interiors: {:?}",
        p.left_out.interiors
    );
    assert!(
        p.left_out
            .interiors
            .iter()
            .any(|(w, r)| w.contains("Pack01CorpseDump") && r == "skip_interiors"),
        "left_out must record Pack01CorpseDump as skip_interiors: {:?}",
        p.left_out.interiors
    );
}

/// `[[override]] hold`: the window moves by the least that takes the point
/// inside by the marker margin, its marker stays inside, and a point no
/// window with the marker can hold is an error.
#[test]
fn an_override_can_make_a_window_hold_a_point_past_its_edge() {
    let side = 14_000.0f32;
    let mut f = facts();
    f.exterior_refs = vec![reference(0x100, MAIN, [0.0, 0.0], false, false)];
    f.clusters = Vec::new();
    f.markers = vec![MarkerRow {
        form: key(0x10),
        editor_id: Some("CitadelMarker".into()),
        name: Some("Citadel".into()),
        world: MAIN.into(),
        at: [0.0, 0.0],
        ..MarkerRow::default()
    }];
    let lim = Limits {
        first_map: 100,
        base_areas: BTreeSet::new(),
        window_side: side,
    };
    let centre = |hold: Vec<[f32; 2]>| {
        let mut cfg = anchor_config("");
        cfg.start = Some("Citadel".into());
        cfg.overrides = vec![Override {
            area: "Citadel".into(),
            hold,
            ..Override::default()
        }];
        run(&f, &cfg, &lim, &BTreeMap::new(), &[]).map(|p| p.maps[0].centre.expect("exterior"))
    };
    assert_eq!(centre(Vec::new()).unwrap(), [0.0, 0.0]);
    // A point inside already moves nothing.
    assert_eq!(centre(vec![[3_000.0, -3_000.0]]).unwrap(), [0.0, 0.0]);
    let reach = side * (0.5 - world::partition::MARKER_MARGIN_SHARE);
    let c = centre(vec![[500.0, 7_100.0]]).unwrap();
    assert_eq!(c[0], 0.0);
    assert!((c[1] - (7_100.0 - reach)).abs() < 1.0, "{c:?}");
    let error = centre(vec![[0.0, 20_000.0]]).unwrap_err().to_string();
    assert!(error.contains("cannot hold"), "{error}");
}

/// Each area arrives by its marker; only a satellite falls back to the
/// marker's own place.
#[test]
fn every_area_has_an_arrival_point() {
    let f = facts();
    let p = run(&f, &config(), &limits(), &BTreeMap::new(), &[]).unwrap();
    let text = serde_json::to_string(&p).unwrap();
    let points = world::arrival_points(&text);
    let with_marker = p.areas.iter().filter(|a| !a.markers.is_empty()).count();
    assert_eq!(points.len(), with_marker);
    let of = |marker: u32| {
        points
            .iter()
            .find(|a| a.marker == key(marker))
            .unwrap_or_else(|| panic!("no arrival for {marker:x}"))
    };
    assert!(!of(0x10).at_marker, "Alpha Town: else its map's entrance");
    assert!(of(0x11).at_marker, "Alpha Gate: else its marker");
    assert_eq!(of(0x10).stem, of(0x11).stem);
}
