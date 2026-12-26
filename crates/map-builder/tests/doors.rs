//! Target B inner doors (crate notes, "Doors"; contracts 12.4): an interior
//! whose room lies behind a closed door in a painted wall. No wall blocker
//! stands in the doorway, the door is a usable door, and the room joins
//! the hall once the door is open, which the map's notes count.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use common::saloon::{FLOOR_Z, form, interior, resident};
use common::scenes::full_base;
use common::*;
use map_builder::{ArtCategory, BackdropBuild, Role, build_map};
use mir::{CellDoc, CellLocation, FormKey, GroundSampler, MapWindow};
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::pro::ExtendedFlags;
use vault_formats::{
    ByteSource, GameProfile, HexGrid, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Prototype, Vfs,
};

const CELL: u32 = 0x7a00;
const DOOR: u32 = 0x7a01;
const ROOMIE: u32 = 0x7a02;
/// The hall south of the wall, the room north of it; the wall between
/// them (y -40 to 60) holds the door at y 10.
const DOOR_AT: [f32; 3] = [0.0, 10.0, FLOOR_Z];
const ROOMIE_AT: [f32; 3] = [0.0, 220.0, FLOOR_Z];

fn cell() -> CellDoc {
    let mut door = teleport_door(DOOR, DOOR_AT, 0, 0, None, None);
    door.teleport = None;
    let mut references = vec![door, resident(ROOMIE, ROOMIE_AT)];
    references.sort_by(|a, b| a.form.cmp(&b.form));
    CellDoc {
        schema_version: mir::SCHEMA_VERSION,
        form: FormKey::new(PLUGIN, CELL),
        editor_id: Some("SynthCabins".into()),
        name: Some("Synthetic Cabins".into()),
        location: CellLocation::Interior,
        flags: 1,
        water_height: None,
        land: None,
        references,
        navmeshes: vec![
            navmesh(0x7a10, &rectangle(-500.0, -400.0, 500.0, -40.0), FLOOR_Z),
            navmesh(0x7a11, &rectangle(-200.0, 60.0, 200.0, 360.0), FLOOR_Z),
        ],
    }
}

/// The scene, and the painted wall hexes: the band between hall and room
/// (the door's hex among them) and the room's side and back walls.
fn scene() -> (Scene, Vec<i32>) {
    let projection = projection();
    let window = MapWindow::from_center([0.0, 0.0], projection.tile_units());
    let frame = frame(&window, &projection);
    let door_hex = frame
        .hex_of_source(f64::from(DOOR_AT[0]), f64::from(DOOR_AT[1]))
        .unwrap();
    let walls: Vec<i32> = (0..40_000)
        .filter(|h| {
            let Some(c) = frame.hex_centre_tile(*h) else {
                return false;
            };
            let p = frame.source_of_tile(c);
            let (x, y) = (p[0] as f32, p[1] as f32);
            let band = (-40.0..60.0).contains(&y) && x.abs() < 520.0;
            let sides = (60.0..400.0).contains(&y) && (200.0..260.0).contains(&x.abs());
            let back = (360.0..420.0).contains(&y) && x.abs() < 260.0;
            band || sides || back
        })
        .collect();
    assert!(walls.contains(&door_hex), "the door stands in the wall");
    let mut options = interior(false, Some([0.0, -200.0]));
    options.backdrop = Some(BackdropBuild {
        wall_hexes: walls.clone(),
        under_floor: None,
    });
    let scene = Scene {
        projection,
        window,
        sampler: GroundSampler::default(),
        tiles: vec![vec![10; 80 * 36], vec![0; 80 * 36]],
        squares: vec![0; 10_000],
        art: vec![image(ArtCategory::Scenery, 24, 50, 70, "cabin door")],
        placements: vec![placement(0, door_hex, Role::Door, true, &form(DOOR))],
        blocked: Vec::new(),
        cells: vec![cell()],
        base: full_base(),
        critter_art: vec![sprite_set("resident", 3)],
        critters: vec![critter(
            0,
            &FormKey::new(PLUGIN, ROOMIE).to_string(),
            "Roomie",
            [ROOMIE_AT[0], ROOMIE_AT[1]],
            0.0,
        )],
        options,
        name: "cabins".into(),
        number: None,
    };
    (scene, walls)
}

fn written(built: &map_builder::Built, scene: &Scene) -> MapFile {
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
        Arc::new(tree(scene.base.clone().into_iter().collect())),
        vec![vault_formats::ModLayer::from_tree("test", tree(files))],
    );
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let bytes = vfs.read(&built.report.map_file).unwrap();
    MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).unwrap()
}

#[test]
fn a_room_behind_a_closed_inner_door_joins_the_hall_once_it_opens() {
    let (scene, walls) = scene();
    let door_hex = scene.placements[0].hex;
    let built = build_map(&scene.input()).unwrap();
    let backdrop = built.backdrop.clone().expect("a painted elevation");
    let map = written(&built, &scene);
    let objects = &map.objects.elevations[0];

    // No wall blocker on the door's hex, and an axis through the door whose
    // two neighbours are walkable and free of wall blockers: the doorway.
    let wall_on = |h: i32| {
        objects
            .iter()
            .any(|o| o.pid == backdrop.blocker_pid && o.hex == Some(h))
    };
    assert!(!wall_on(door_hex), "a wall blocker on the door's hex");
    let axis = (0..3u8).find(|k| {
        [*k, k + 3].iter().all(|d| {
            HexGrid::neighbor(door_hex, *d)
                .ok()
                .flatten()
                .is_some_and(|n| built.walkable[n as usize] && !wall_on(n))
        })
    });
    assert!(
        axis.is_some(),
        "no walkable way through the doorway; notes {:#?}",
        built.report.notes
    );
    // The rest of the band keeps its wall blockers.
    let kept = walls.iter().filter(|h| wall_on(**h)).count();
    assert!(
        kept + 8 >= walls.len(),
        "{kept} of {} walls kept",
        walls.len()
    );

    // The door: a door object, closed, of a prototype offering Use.
    let door = objects
        .iter()
        .find(|o| o.hex == Some(door_hex) && o.pid >> 24 == 2)
        .expect("the door object");
    assert!(matches!(
        door.state,
        ObjectState::Other {
            detail: ObjectDetail::Door(_),
            ..
        }
    ));
    let proto = built
        .layer
        .files()
        .iter()
        .filter(|(p, _)| p.starts_with("proto/scenery/") && p.ends_with(".pro"))
        .filter_map(|(_, b)| Prototype::parse_for(b, GameProfile::Fallout2).ok())
        .find(|p| p.pid == door.pid)
        .expect("the door's prototype");
    assert!(proto.extended.contains(ExtendedFlags::USE), "{proto:?}");

    // Closed, the door parts hall and room; open, they are one, and the
    // person in the room stands in the entrance's component.
    let roomie = built
        .report
        .critters
        .first()
        .expect("the person placed")
        .hex;
    let entry = built.report.entry_hex;
    let reach = |open: bool| {
        let others: Vec<_> = objects
            .iter()
            .filter(|o| !(open && o.hex == Some(door_hex) && o.pid == door.pid))
            .filter(|o| o.pid >> 24 != 1)
            .cloned()
            .collect();
        let blocked = map_builder::islands::engine_blocked(&others);
        let mut seen = BTreeSet::from([entry]);
        let mut stack = vec![entry];
        while let Some(h) = stack.pop() {
            for d in 0..6 {
                if let Ok(Some(n)) = HexGrid::neighbor(h, d)
                    && !blocked[n as usize]
                    && seen.insert(n)
                {
                    stack.push(n);
                }
            }
        }
        seen
    };
    assert!(
        !reach(false).contains(&roomie),
        "the closed door parts them"
    );
    assert!(reach(true).contains(&roomie), "the open door joins them");

    // The notes: the door joins two sides, and with the doors open the
    // elevation is one component holding everybody.
    let notes = built.report.notes.join("\n");
    assert!(
        notes.contains("inner doors: 1 on painted elevations; 1 join two walkable sides"),
        "{notes}"
    );
    assert!(
        notes.contains(&format!(
            "door {} on elevation 0 hex {door_hex}: joins",
            form(DOOR)
        )),
        "{notes}"
    );
    assert!(
        notes.contains("walkable components with the doors open: 1 ")
            && notes.contains("with the doors closed: 2;")
            && notes.contains("people outside the entrance's component with the doors open: none"),
        "{notes}"
    );
    // Deterministic.
    let again = build_map(&scene.input()).unwrap();
    assert_eq!(again.layer.files(), built.layer.files());
}

#[test]
fn the_tile_target_keeps_its_doors_as_they_were() {
    let (mut scene, _) = scene();
    scene.options.backdrop = None;
    let built = build_map(&scene.input()).unwrap();
    let notes = built.report.notes.join("\n");
    assert!(!notes.contains("inner doors:"), "{notes}");
    assert!(!notes.contains("with the doors open"), "{notes}");
}

/// `BuildOptions::state_doors`: the door's art has two equal frames, so
/// that the engine's frame number can say it is open; without it, one, and
/// nothing else of the layer differs.
#[test]
fn a_door_whose_state_a_script_reads_has_an_open_frame() {
    let (mut scene, _) = scene();
    let art = |scene: &Scene| -> std::collections::BTreeMap<String, Vec<u8>> {
        build_map(&scene.input())
            .unwrap()
            .layer
            .files()
            .iter()
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect()
    };
    let before = art(&scene);
    scene.options.state_doors.insert(form(0x7aff));
    assert_eq!(art(&scene), before, "no such door");
    scene.options.state_doors.insert(form(DOOR));
    let after = art(&scene);
    assert!(before.keys().eq(after.keys()));
    let changed: Vec<&String> = before.keys().filter(|p| before[*p] != after[*p]).collect();
    let [path] = changed.as_slice() else {
        panic!("only the door's art changes: {changed:?}");
    };
    assert!(path.starts_with("art/scenery/"), "{path}");
    let frames = |bytes: &[u8]| {
        let frm = vault_formats::FrmArchive::parse(bytes).unwrap();
        (0..frm.frame_count())
            .map(|f| {
                let f = frm.frame(0, f).unwrap();
                (f.width, f.height, f.displacement, f.pixels().to_vec())
            })
            .collect::<Vec<_>>()
    };
    let (one, two) = (frames(&before[*path]), frames(&after[*path]));
    assert_eq!(one.len(), 1);
    assert_eq!(two.len(), 2);
    assert_eq!(two[0], one[0]);
    assert_eq!(two[1], one[0]);
}
