//! Target B's approach rules (crate notes, "Target B"; contracts 12.4,
//! "Interaction"): every interactive object gets a walkable neighbour
//! joined to the main walkable area, or is reported. Synthetic scenes
//! only: an item closed in by furniture is moved for the reach across one
//! hex; a way may cross the wall hex left to an item and short stretches
//! of ground the navmesh leaves out; a container closed in by its own
//! footprint opens one hex of it; a reference reached on another storey is
//! listed apart, not as unreachable.

mod common;

use common::*;
use map_builder::{
    BackdropBuild, ElevationInput, GroundTiles, LayerInput, LayerOptions, MapInput, Role,
    build_layer, build_map,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use vault_formats::map::MapFile;
use vault_formats::{
    ByteSource, GameProfile, HexGrid, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Vfs,
};

fn map_of(built: &map_builder::Built, base: &BTreeMap<String, Vec<u8>>) -> MapFile {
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
    let bytes = vfs.read(&built.report.map_file).unwrap();
    MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).unwrap()
}

fn painted(walls: Vec<i32>) -> Option<BackdropBuild> {
    Some(BackdropBuild {
        wall_hexes: walls,
        under_floor: None,
    })
}

fn ring(hex: i32) -> Vec<i32> {
    (0..6)
        .filter_map(|d| HexGrid::neighbor(hex, d).ok().flatten())
        .collect()
}

fn index_of(scene: &Scene, role: Role) -> usize {
    scene
        .placements
        .iter()
        .position(|p| p.role == role)
        .unwrap()
}

/// The item's hex closed in: its six neighbours are the slicer's blocked
/// hexes (a counter's body), which no pass opens. The engine needs a
/// walkable neighbour (its approach walks to the object's hex less one
/// step), so the item is moved to a walkable hex two steps away and drawn
/// where it was.
#[test]
fn an_item_on_furniture_is_moved_for_the_reach_across_one_hex() {
    let mut s = town();
    let frame = s.frame();
    let item = index_of(&s, Role::Item);
    let at = hex_at(&frame, 50.0, 50.0);
    s.placements[item].hex = at;
    s.placements[item].displacement = [3, -2];
    s.blocked.extend(ring(at));
    let reference = s.placements[item].reference.clone();

    // Target A: nothing moves.
    let a = build_map(&s.input()).unwrap();
    let written = |b: &map_builder::Built| {
        b.objects
            .iter()
            .find(|o| o.reference == reference)
            .unwrap()
            .hex
    };
    assert_eq!(written(&a), at);

    s.options.backdrop = painted(Vec::new());
    let b = build_map(&s.input()).unwrap();
    let report = b.backdrop.clone().unwrap();
    assert!(report.unreachable.is_empty(), "{report:?}");
    assert_eq!(report.moved_for_reach.len(), 1, "{report:?}");
    let to = written(&b);
    assert_ne!(to, at);
    let near: Vec<i32> = ring(at);
    assert!(!near.contains(&to) && near.iter().any(|n| ring(*n).contains(&to)));
    assert!(b.walkable[to as usize], "moved onto walkable ground");
    assert!(
        report.moved_for_reach[0].ends_with(&format!("hex {at} to {to}")),
        "{report:?}"
    );
    // Drawn where it was: hex centre plus displacement is unchanged.
    let map = map_of(&b, &s.base);
    let id = b
        .objects
        .iter()
        .find(|o| o.reference == reference)
        .unwrap()
        .id;
    let object = map.objects.elevations[0]
        .iter()
        .find(|o| o.id == id)
        .unwrap();
    let grid = HexGrid::default();
    let before = grid.hex_center(at).unwrap();
    let after = grid.hex_center(to).unwrap();
    assert_eq!(
        [
            after[0] + i64::from(object.displacement[0]),
            after[1] + i64::from(object.displacement[1])
        ],
        [before[0] + 3, before[1] - 2]
    );
    // Deterministic.
    let again = build_map(&s.input()).unwrap();
    assert_eq!(again.layer.files(), b.layer.files());
}

/// A container off the navmesh, closed in by the slicer's blocked hexes
/// but for two sides: one through a wall hex left to an item lying on it,
/// then ground the navmesh leaves out. Neither is a plain wall hex, so the
/// wall passes alone find no way; the item's wall hex and the ground are
/// crossed (and opened) by the later passes.
#[test]
fn a_way_crosses_an_item_s_wall_hex_and_ground_the_navmesh_leaves_out() {
    let mut s = town();
    let frame = s.frame();
    let container = index_of(&s, Role::Container);
    let item = index_of(&s, Role::Item);
    // Two hexes east of the navmesh square's edge (tile 60).
    let at = hex_at(&frame, 61.4, 50.0);
    s.placements[container].hex = at;
    let neighbours = ring(at);
    // The neighbour nearest the square: the item's hex, a wall hex.
    let centre = |h: i32| frame.hex_centre_tile(h).unwrap();
    let toward = *neighbours
        .iter()
        .min_by(|a, b| centre(**a)[0].total_cmp(&centre(**b)[0]))
        .unwrap();
    s.placements[item].hex = toward;
    s.blocked
        .extend(neighbours.iter().copied().filter(|h| *h != toward));
    s.options.backdrop = painted(vec![at, toward]);
    let b = build_map(&s.input()).unwrap();
    let report = b.backdrop.clone().unwrap();
    assert!(report.unreachable.is_empty(), "{report:?}");
    // Both objects' hexes skipped their wall; the way was opened.
    assert_eq!(report.skipped_on_objects, 2, "{report:?}");
    assert!(report.opened_for_approach >= 1, "{report:?}");
    assert!(b.walkable[toward as usize], "the item's hex is on the way");
}

/// A container whose own furniture footprint covers every neighbour (a
/// corner desk around its anchor): its own approach opens one hex of its
/// own footprint. Another reference's footprint stays closed.
#[test]
fn a_container_closed_in_by_its_own_footprint_opens_one_hex_of_it() {
    let build = |own: bool| {
        let mut s = town();
        let frame = s.frame();
        let container = index_of(&s, Role::Container);
        let at = hex_at(&frame, 50.0, 50.0);
        s.placements[container].hex = at;
        let c = frame.hex_centre_tile(at).unwrap();
        // A hexagon through the six neighbours' centres, a little outside
        // them: every neighbour's centre lies inside, the next ring's not.
        let corners: Vec<[f32; 2]> = ring(at)
            .iter()
            .map(|n| {
                let p = frame.hex_centre_tile(*n).unwrap();
                let q = [c[0] + 1.2 * (p[0] - c[0]), c[1] + 1.2 * (p[1] - c[1])];
                let src = frame.source_of_tile(q);
                [src[0] as f32, src[1] as f32]
            })
            .collect();
        let owner = if own {
            s.placements[container].reference.clone()
        } else {
            s.placements[index_of(&s, Role::Scenery)].reference.clone()
        };
        s.options.footprints.insert(owner, corners);
        s.options.backdrop = painted(Vec::new());
        (build_map(&s.input()).unwrap(), at)
    };
    let (b, at) = build(true);
    let report = b.backdrop.clone().unwrap();
    assert!(report.unreachable.is_empty(), "{report:?}");
    assert_eq!(report.opened_for_approach, 1, "{report:?}");
    assert!(ring(at).iter().any(|n| b.walkable[*n as usize]));
    let (other, _) = build(false);
    let report = other.backdrop.clone().unwrap();
    assert_eq!(report.unreachable.len(), 1, "{report:?}");
}

/// Interactive furniture (a bed a script names) closed in by its own
/// footprint: its own approach opens one hex of it, as a container's.
#[test]
fn interactive_furniture_closed_in_by_its_own_footprint_opens_one_hex_of_it() {
    let mut s = town();
    let frame = s.frame();
    let bed = index_of(&s, Role::Scenery);
    let at = hex_at(&frame, 50.0, 50.0);
    s.placements[bed].hex = at;
    let c = frame.hex_centre_tile(at).unwrap();
    let corners: Vec<[f32; 2]> = ring(at)
        .iter()
        .map(|n| {
            let p = frame.hex_centre_tile(*n).unwrap();
            let q = [c[0] + 1.2 * (p[0] - c[0]), c[1] + 1.2 * (p[1] - c[1])];
            let src = frame.source_of_tile(q);
            [src[0] as f32, src[1] as f32]
        })
        .collect();
    let reference = s.placements[bed].reference.clone();
    s.options.interactive.insert(reference.clone());
    s.options.footprints.insert(reference, corners);
    s.options.backdrop = painted(Vec::new());
    let b = build_map(&s.input()).unwrap();
    let report = b.backdrop.clone().unwrap();
    assert!(report.unreachable.is_empty(), "{report:?}");
    assert!(ring(at).iter().any(|n| b.walkable[*n as usize]));
}

/// A reference placed on two elevations (a storey's copy) reached on the
/// upper one only: not unreachable, listed apart for the lower one.
#[test]
fn a_reference_reached_on_another_storey_is_listed_apart() {
    let s = town();
    let frame = s.frame();
    let container = index_of(&s, Role::Container);
    let at = s.placements[container].hex;
    let reference = s.placements[container].reference.clone();
    let mut lower_blocked = s.blocked.clone();
    lower_blocked.extend(ring(at));
    fn elevation<'a>(s: &'a Scene, blocked: &'a [i32]) -> ElevationInput<'a> {
        ElevationInput {
            sampler: &s.sampler,
            ground: GroundTiles {
                tiles: &s.tiles,
                squares: &s.squares,
            },
            art: &s.art,
            placements: &s.placements,
            blocked_hexes: blocked,
            interior: None,
            level: None,
            backdrop: painted(Vec::new()),
        }
    }
    let input = LayerInput {
        landing: None,
        layer_id: "synthetic-layer",
        layer_name: "Synthetic layer",
        base_files: &s.base,
        critter_art: &s.critter_art,
        maps: vec![MapInput {
            map_name: "storeys",
            map_number: None,
            window: s.window,
            projection: &s.projection,
            elevations: vec![elevation(&s, &lower_blocked), elevation(&s, &s.blocked)],
            entrance_elevation: None,
            cells: &s.cells,
            critters: &s.critters,
            options: s.options.clone(),
        }],
        stairs: Vec::new(),
        options: LayerOptions {
            link_doors: false,
            close_unreached: false,
            ..LayerOptions::default()
        },
    };
    let _ = frame;
    let built = build_layer(&input).unwrap();
    let report = built.maps[0].backdrop.clone().unwrap();
    assert!(report.unreachable.is_empty(), "{report:?}");
    assert_eq!(
        report.reached_elsewhere,
        vec![format!("{reference} on elevation 0 hex {at}")]
    );
}

/// `view_box_only`: nothing outside the engine's view border walks, the
/// rest is as before, and the map's notes count what was closed.
#[test]
fn a_map_closed_to_its_camera_box_walks_nothing_outside_it() {
    // The town with one navmesh triangle over most of the window, past the
    // border on every side.
    let wide = || {
        let mut s = town();
        let frame = s.frame();
        let c = |a: f64, b: f64| {
            let p = frame.source_of_tile([a, b]);
            [p[0] as f32, p[1] as f32]
        };
        let triangle = [c(4.0, 4.0), c(96.0, 4.0), c(4.0, 96.0)];
        s.cells[0]
            .navmeshes
            .push(navmesh(0x9000, &[triangle], 100.0));
        s
    };
    let open = build_map(&wide().input()).unwrap();
    let mut s = wide();
    s.options.view_box_only = true;
    let boxed = build_map(&s.input()).unwrap();
    let outside = |b: &map_builder::Built| {
        (0..40_000)
            .filter(|h| b.walkable[*h as usize] && !map_builder::inside_view_border(*h))
            .count()
    };
    assert!(outside(&open) > 0, "the scene walks past the border");
    assert_eq!(outside(&boxed), 0);
    for h in (0..40_000).filter(|h| map_builder::inside_view_border(*h)) {
        assert_eq!(
            open.walkable[h as usize], boxed.walkable[h as usize],
            "hex {h}"
        );
    }
    assert!(
        boxed
            .report
            .notes
            .iter()
            .any(|n| n.contains("outside the camera box")),
        "{:?}",
        boxed.report.notes
    );
}

/// Two floors whose navmesh stops either side of a door (the source joins
/// them with a door link, not with triangles): the build joins them through
/// the door, so the room behind it is not an island.
#[test]
fn a_door_joins_the_floors_its_navmesh_leaves_apart() {
    let mut s = town();
    let frame = s.frame();
    let c = |a: f64, b: f64| {
        let p = frame.source_of_tile([a, b]);
        [p[0] as f32, p[1] as f32]
    };
    // The town's floor goes; each cell's corner sliver stays, so slope
    // alone decides nothing.
    let town_floor = navmesh(0x2000, &[], 100.0).form;
    for cell in &mut s.cells {
        cell.navmeshes.retain(|n| n.form != town_floor);
    }
    let quad = |a0: f64, a1: f64| {
        [
            [c(a0, 40.0), c(a1, 40.0), c(a1, 60.0)],
            [c(a0, 40.0), c(a1, 60.0), c(a0, 60.0)],
        ]
    };
    let mut triangles = quad(40.0, 49.4).to_vec();
    triangles.extend(quad(50.6, 60.0));
    s.cells[0]
        .navmeshes
        .push(navmesh(0x9100, &triangles, 100.0));
    let door = index_of(&s, Role::Door);
    let at = hex_at(&frame, 50.0, 50.0);
    s.placements[door].hex = at;
    s.options.backdrop = painted(Vec::new());
    let b = build_map(&s.input()).unwrap();
    let west = hex_at(&frame, 43.0, 50.0);
    let east = hex_at(&frame, 57.0, 50.0);
    assert!(
        b.walkable[west as usize] && b.walkable[east as usize],
        "{:?} {} walkable; west {} east {}; {:?}",
        (40..60)
            .map(|t| u8::from(b.walkable[hex_at(&frame, f64::from(t), 50.0) as usize]))
            .collect::<Vec<_>>(),
        b.walkable.iter().filter(|w| **w).count(),
        b.walkable[west as usize],
        b.walkable[east as usize],
        b.report.notes
    );
    // One walk from the west floor reaches the east one (through the
    // door's own hex, which a walker opens).
    let mut seen = std::collections::BTreeSet::from([west]);
    let mut stack = vec![west];
    while let Some(h) = stack.pop() {
        for n in ring(h) {
            if (b.walkable[n as usize] || n == at) && seen.insert(n) {
                stack.push(n);
            }
        }
    }
    assert!(seen.contains(&east), "the door joins the two floors");
}

/// `entrance_in_main`: with an exterior entrance point beside a small
/// separate pocket, the entrance is still sought in the largest component
/// (at its hex nearest the point), not in the pocket.
#[test]
fn a_default_entrance_lands_in_the_largest_component_not_a_perch() {
    let scene = |main: bool| {
        let mut s = town();
        let frame = s.frame();
        let c = |a: f64, b: f64| {
            let p = frame.source_of_tile([a, b]);
            [p[0] as f32, p[1] as f32]
        };
        // A pocket two tiles across, well apart from the town square.
        let pocket = [
            [c(70.0, 70.0), c(72.0, 70.0), c(72.0, 72.0)],
            [c(70.0, 70.0), c(72.0, 72.0), c(70.0, 72.0)],
        ];
        s.cells[0].navmeshes.push(navmesh(0x9200, &pocket, 100.0));
        s.options.entrance_near = Some(c(71.0, 71.0));
        s.options.entrance_in_main = main;
        (build_map(&s.input()).unwrap(), frame)
    };
    let (perch, _) = scene(false);
    let (main, frame) = scene(true);
    let pocket_hex = |h: i32| {
        let t = frame.hex_centre_tile(h).unwrap();
        t[0] > 65.0 && t[1] > 65.0
    };
    assert!(pocket_hex(perch.report.entry_hex), "without it: the pocket");
    assert!(
        !pocket_hex(main.report.entry_hex),
        "with it: the town square"
    );
    assert!(main.report.entrance.in_main);
}
