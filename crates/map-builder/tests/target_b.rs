//! Target B (contracts 12.2): a painted elevation's floor is the blank
//! tile, it adds no tile, and each wall hex gets one wall blocker sharing
//! one placeholder art entry and one prototype; and clean examine text
//! (`BuildOptions::clean_descriptions`).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::*;
use map_builder::{
    BackdropBuild, ElevationInput, LayerInput, LayerOptions, MapInput, Role, build_layer, build_map,
};
use vault_formats::map::MapFile;
use vault_formats::pro::BasicFlags;
use vault_formats::{ByteSource, GameProfile, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Vfs};

fn mounted(layer: &emit::ModLayer, base: &BTreeMap<String, Vec<u8>>) -> LayeredVfs {
    let tree = |files: Vec<(String, Vec<u8>)>| {
        MemoryDir::new(
            files
                .into_iter()
                .map(|(path, bytes)| (path, ByteSource::new(bytes).unwrap())),
        )
        .unwrap()
    };
    let mut files: Vec<(String, Vec<u8>)> = layer
        .files()
        .iter()
        .map(|(p, b)| (p.clone(), b.clone()))
        .collect();
    files.push((
        "vault-mod.toml".into(),
        layer.manifest_text().unwrap().into_bytes(),
    ));
    LayeredVfs::new(
        Arc::new(tree(base.clone().into_iter().collect())),
        vec![vault_formats::ModLayer::from_tree("test", tree(files))],
    )
}

fn map_of(built: &map_builder::Built, base: &BTreeMap<String, Vec<u8>>) -> MapFile {
    let vfs = mounted(&built.layer, base);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let bytes = vfs.read(&built.report.map_file).unwrap();
    MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).unwrap()
}

/// Hexes of a short wall west of the walkable square, and the door's hex.
fn walls(scene: &Scene) -> Vec<i32> {
    let frame = scene.frame();
    let mut walls: Vec<i32> = (42..58)
        .map(|t| hex_at(&frame, 42.0, f64::from(t)))
        .collect();
    let door = scene
        .placements
        .iter()
        .find(|p| p.role == Role::Door)
        .unwrap()
        .hex;
    walls.push(door);
    walls.push(walls[0]);
    walls
}

#[test]
fn a_painted_elevation_has_blank_floor_and_one_wall_blocker_per_hex() {
    let plain = town();
    let mut painted = town();
    let wall_hexes = walls(&painted);
    painted.options.backdrop = Some(BackdropBuild {
        wall_hexes: wall_hexes.clone(),
    });
    let a = build_map(&plain.input()).unwrap();
    let b = build_map(&painted.input()).unwrap();
    assert!(a.backdrop.is_none());
    let report = b.backdrop.clone().expect("a backdrop report");

    // No library tile is written: the tiles list holds the two reserved
    // entries only (Target A adds the two library tiles).
    let tiles = |l: &emit::ModLayer| {
        l.files()
            .keys()
            .filter(|p| p.starts_with("art/tiles/") && p.ends_with(".frm"))
            .count()
    };
    assert_eq!(tiles(&a.layer), tiles(&b.layer) + 2);
    assert_eq!(report.tiles_not_written, 2);
    let map = map_of(&b, &plain.base);
    let floor = map.tiles[0].as_ref().unwrap();
    assert!(
        floor.iter().all(|pair| pair.word & 0xfff == 1),
        "every floor square is the blank tile"
    );

    // One blocker per distinct wall hex but the door's, all one prototype
    // and one placeholder art entry of the walls list.
    let distinct: std::collections::BTreeSet<i32> = wall_hexes.iter().copied().collect();
    let expected = distinct.len() - 1;
    assert_eq!(report.blockers, vec![expected]);
    assert_eq!(report.skipped_on_doors, 1);
    assert_eq!(report.elevations, vec![0]);
    assert_eq!(report.blocker_pid >> 24, 3, "a wall prototype");
    assert!(report.blocker_file.starts_with("proto/walls/"));
    let blockers: Vec<_> = map.objects.elevations[0]
        .iter()
        .filter(|o| o.pid == report.blocker_pid)
        .collect();
    assert_eq!(blockers.len(), expected);
    assert!(blockers.iter().all(|o| o.art_id == report.art_fid));
    assert_eq!(report.art_fid >> 24, 3, "wall art");
    for object in &blockers {
        // Blocks movement, sight and shots, as a blocking wall strip.
        assert_eq!(
            object.flags.0
                & (BasicFlags::NONBLOCKING.0
                    | BasicFlags::LIGHT_THROUGH.0
                    | BasicFlags::PROJECTILE_THROUGH.0),
            0
        );
        let hex = object.hex.unwrap();
        assert!(!b.walkable[hex as usize], "a wall hex is never walkable");
    }
    // The list grew by one entry for the art, one prototype for the walls.
    assert_eq!(
        b.report.art_entries.get("walls").copied().unwrap_or(0),
        a.report.art_entries.get("walls").copied().unwrap_or(0) + 1
    );
    assert_eq!(
        b.report.prototypes.get("walls").copied().unwrap_or(0),
        a.report.prototypes.get("walls").copied().unwrap_or(0) + 1
    );
    // The invisible blockers still seal the walkable ground; none stands
    // on a wall hex.
    assert!(b.report.blockers > 0);
    let sealing: Vec<i32> = map.objects.elevations[0]
        .iter()
        .filter(|o| o.pid != report.blocker_pid)
        .filter_map(|o| o.hex)
        .filter(|h| distinct.contains(h))
        .collect();
    let door = painted
        .placements
        .iter()
        .find(|p| p.role == Role::Door)
        .unwrap()
        .hex;
    assert!(sealing.iter().all(|h| *h == door), "{sealing:?}");
    // The entrance and every walkable hex are as reachable as before:
    // walls stand west of the floor only.
    assert_eq!(a.report.entry_hex, b.report.entry_hex);
    // Deterministic.
    let again = build_map(&painted.input()).unwrap();
    assert_eq!(again.layer.files(), b.layer.files());
}

fn layer_map<'a>(scene: &'a Scene, name: &'a str, backdrop: Option<BackdropBuild>) -> MapInput<'a> {
    MapInput {
        map_name: name,
        map_number: None,
        window: scene.window,
        projection: &scene.projection,
        elevations: vec![ElevationInput {
            sampler: &scene.sampler,
            ground: map_builder::GroundTiles {
                tiles: &scene.tiles,
                squares: &scene.squares,
            },
            art: &scene.art,
            placements: &scene.placements,
            blocked_hexes: &scene.blocked,
            interior: None,
            level: None,
            backdrop,
        }],
        entrance_elevation: None,
        cells: &scene.cells,
        critters: &scene.critters,
        options: scene.options.clone(),
    }
}

#[test]
fn a_painted_layer_shares_one_blocker_prototype_across_maps() {
    let scene = town();
    let backdrop = Some(BackdropBuild {
        wall_hexes: walls(&scene),
    });
    let input = |maps| LayerInput {
        layer_id: "synthetic-layer",
        layer_name: "Synthetic layer",
        base_files: &scene.base,
        critter_art: &scene.critter_art,
        maps,
        stairs: Vec::new(),
        options: LayerOptions {
            link_doors: false,
            ..LayerOptions::default()
        },
    };
    let built = build_layer(&input(vec![
        layer_map(&scene, "synth", backdrop.clone()),
        layer_map(&scene, "other", backdrop.clone()),
        layer_map(&scene, "plain", None),
    ]))
    .unwrap();
    let a = built.maps[0].backdrop.clone().unwrap();
    let b = built.maps[1].backdrop.clone().unwrap();
    assert_eq!((a.blocker_pid, a.art_fid), (b.blocker_pid, b.art_fid));
    assert!(built.maps[2].backdrop.is_none());
    let plain = build_layer(&input(vec![
        layer_map(&scene, "synth", None),
        layer_map(&scene, "other", None),
        layer_map(&scene, "plain", None),
    ]))
    .unwrap();
    let walls = |b: &map_builder::BuiltLayer| b.maps[0].report.prototypes.get("walls").copied();
    assert_eq!(
        walls(&built),
        walls(&plain).map(|n| n + 1),
        "one wall prototype"
    );
    // A map-level backdrop in a layer is refused: each elevation carries
    // its own.
    let mut wrong = scene.options.clone();
    wrong.backdrop = backdrop;
    let mut map = layer_map(&scene, "synth", None);
    map.options = wrong;
    let error = build_layer(&input(vec![map])).unwrap_err();
    assert!(
        error.to_string().contains("BuildOptions::backdrop"),
        "{error}"
    );
}

fn messages(layer: &emit::ModLayer) -> Vec<String> {
    layer
        .files()
        .iter()
        .filter(|(p, _)| p.starts_with("text/") && p.ends_with(".msg"))
        .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
        .collect()
}

#[test]
fn clean_descriptions_name_no_model_path() {
    let mut scene = town();
    for (i, image) in scene.art.iter_mut().enumerate() {
        image.source = format!("meshes\\architecture\\town\\piece{i:02}.nif");
    }
    let door = scene
        .placements
        .iter()
        .find(|p| p.role == Role::Door)
        .unwrap()
        .reference
        .clone();
    // Today's text names the model.
    let today = build_map(&scene.input()).unwrap();
    assert!(
        messages(&today.layer)
            .iter()
            .any(|t| t.contains("meshes") && t.contains(".nif"))
    );
    scene.options.clean_descriptions = true;
    scene
        .options
        .display_names
        .insert(door.clone(), "Front Door".into());
    let clean = build_map(&scene.input()).unwrap();
    let texts = messages(&clean.layer);
    for text in &texts {
        assert!(!text.contains('\\'), "{text}");
        assert!(!text.to_ascii_lowercase().contains("meshes"), "{text}");
        assert!(!text.to_ascii_lowercase().contains(".nif"), "{text}");
    }
    let all = texts.join("\n");
    assert!(all.contains("Front Door"), "the display name is used");
    assert!(all.contains("A wall."), "a generic text by role");
    // Only text changed: the maps are the same objects.
    assert_eq!(today.report.objects, clean.report.objects);
}
