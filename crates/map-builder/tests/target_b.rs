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
        under_floor: None,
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
        under_floor: None,
    });
    let input = |maps| LayerInput {
        landing: None,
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

/// Target B's interaction guarantee (contracts 12.4, "Interaction"): no
/// wall blocker on an interactive object's hex, a way opened through wall
/// hexes to one walled in, the use flag on usable scenery and the talk
/// flag on a person.
#[test]
fn interactive_objects_keep_their_hex_an_approach_and_their_flags() {
    use vault_formats::pro::{CritterFlags, ExtendedFlags, PrototypeData};
    use vault_formats::{HexGrid, Prototype};
    let mut s = town();
    let frame = s.frame();
    let container = s
        .placements
        .iter()
        .find(|p| p.role == Role::Container)
        .unwrap()
        .hex;
    let rock = s
        .placements
        .iter()
        .find(|p| p.role == Role::Scenery)
        .unwrap()
        .reference
        .clone();
    // The container's own hex and two rings of wall hexes around it.
    let mut walls = vec![container];
    let mut ring = vec![container];
    for _ in 0..2 {
        let mut next = Vec::new();
        for h in &ring {
            for d in 0..6 {
                if let Ok(Some(n)) = HexGrid::neighbor(*h, d)
                    && !walls.contains(&n)
                {
                    walls.push(n);
                    next.push(n);
                }
            }
        }
        ring = next;
    }
    s.options.backdrop = Some(BackdropBuild {
        wall_hexes: walls.clone(),
        under_floor: None,
    });
    s.options.interactive.insert(rock.clone());
    let person = "synthetic.esm:00c001";
    s.critter_art = vec![sprite_set("resident", 3)];
    let at = frame.source_of_tile([50.0, 50.0]);
    s.critters = vec![critter(0, person, "Pat", [at[0] as f32, at[1] as f32], 0.0)];
    s.options.interaction = Some(map_builder::Interaction {
        usable: [rock.clone()].into(),
        talk: [person.to_owned()].into(),
        barter: [person.to_owned()].into(),
    });
    let b = build_map(&s.input()).unwrap();
    let report = b.backdrop.clone().expect("a backdrop report");
    assert_eq!(report.skipped_on_objects, 1, "{report:?}");
    assert!(report.opened_for_approach >= 1, "{report:?}");
    assert!(report.unreachable.is_empty(), "{report:?}");
    let map = map_of(&b, &s.base);
    let objects = &map.objects.elevations[0];
    assert!(
        !objects
            .iter()
            .any(|o| o.pid == report.blocker_pid && o.hex == Some(container)),
        "no wall blocker on the container's hex"
    );
    assert!(
        (0..6).any(|d| HexGrid::neighbor(container, d)
            .ok()
            .flatten()
            .is_some_and(|n| b.walkable[n as usize])),
        "the container has a walkable neighbour"
    );
    // The flags, read back from the prototypes the objects name.
    let protos: Vec<Prototype> = b
        .layer
        .files()
        .iter()
        .filter(|(p, _)| p.starts_with("proto/") && p.ends_with(".pro"))
        .filter_map(|(_, bytes)| Prototype::parse_for(bytes, GameProfile::Fallout2).ok())
        .collect();
    let ext_of = |reference: &str| {
        let id = b
            .objects
            .iter()
            .find(|o| o.reference == reference)
            .unwrap()
            .pid;
        protos.iter().find(|p| p.pid == id).unwrap().extended
    };
    assert!(ext_of(&rock).contains(ExtendedFlags::USE));
    assert!(ext_of(person).contains(ExtendedFlags::TALK));
    let person_pid = b
        .objects
        .iter()
        .find(|o| o.reference == person)
        .unwrap()
        .pid;
    let PrototypeData::Critter(trader) = &protos.iter().find(|p| p.pid == person_pid).unwrap().data
    else {
        panic!("a person is a critter");
    };
    assert!(trader.flags.contains(CritterFlags::BARTER));

    // Without the interaction options (`None`) nothing of it is set.
    let plain = town();
    let a = build_map(&plain.input()).unwrap();
    let protos_a: Vec<Prototype> = a
        .layer
        .files()
        .iter()
        .filter(|(p, _)| p.starts_with("proto/scenery/") && p.ends_with(".pro"))
        .filter_map(|(_, bytes)| Prototype::parse_for(bytes, GameProfile::Fallout2).ok())
        .collect();
    let rock_pid = a.objects.iter().find(|o| o.reference == rock).unwrap().pid;
    assert!(
        !protos_a
            .iter()
            .find(|p| p.pid == rock_pid)
            .unwrap()
            .extended
            .contains(ExtendedFlags::USE)
    );
}

// --- Under-floor tiles ----------------------------------------------------------

fn tile(value: u8) -> Vec<u8> {
    vec![value; 80 * 36]
}

/// The pixels of floor tile list entry `entry` as the layer wrote it.
fn tile_pixels(layer: &emit::ModLayer, entry: u16) -> Vec<u8> {
    let files = layer.files();
    let list = String::from_utf8(files["art/tiles/tiles.lst"].clone()).unwrap();
    let name = list.lines().nth(usize::from(entry)).unwrap().trim();
    let frm = vault_formats::FrmArchive::parse(&files[&format!("art/tiles/{name}")]).unwrap();
    frm.frame(0, 0).unwrap().pixels().to_vec()
}

#[test]
fn under_floor_tiles_fill_a_painted_floor_and_share_one_library() {
    use map_builder::UnderFloor;
    let scene = town();
    let wall_hexes = walls(&scene);
    // Map one: tiles A, B, an unused C, and D equal to A; squares blank,
    // A, B, D in turn. Map two: A again and E.
    let first = UnderFloor {
        tiles: vec![tile(30), tile(40), tile(50), tile(30)],
        squares: (0..10_000).map(|q| [0, 2, 3, 5][q % 4]).collect(),
    };
    let second = UnderFloor {
        tiles: vec![tile(30), tile(60)],
        squares: (0..10_000).map(|q| [2, 3][q % 2]).collect(),
    };
    let painted = |under: Option<UnderFloor>| {
        Some(BackdropBuild {
            wall_hexes: wall_hexes.clone(),
            under_floor: under,
        })
    };
    let input = |maps| LayerInput {
        landing: None,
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
    let blank = build_layer(&input(vec![
        layer_map(&scene, "synth", painted(None)),
        layer_map(&scene, "other", painted(None)),
    ]))
    .unwrap();
    let built = build_layer(&input(vec![
        layer_map(&scene, "synth", painted(Some(first))),
        layer_map(&scene, "other", painted(Some(second))),
    ]))
    .unwrap();
    let frms = |b: &map_builder::BuiltLayer| {
        b.layer
            .files()
            .keys()
            .filter(|p| p.starts_with("art/tiles/") && p.ends_with(".frm"))
            .count()
    };
    // A, B and E: C is unused and D shares A's entry.
    assert_eq!(frms(&built), frms(&blank) + 3);
    let a = built.maps[0].backdrop.clone().unwrap();
    let b = built.maps[1].backdrop.clone().unwrap();
    assert_eq!((a.under_floor_tiles, a.under_floor_new), (2, 2));
    assert_eq!((b.under_floor_tiles, b.under_floor_new), (2, 1));
    assert_eq!(
        (a.under_floor_squares, b.under_floor_squares),
        (7_500, 10_000)
    );
    // The written squares.
    let vfs = mounted(&built.layer, &scene.base);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let parse = |file: &str| {
        MapFile::parse_for(&vfs.read(file).unwrap(), &catalog, GameProfile::Fallout2).unwrap()
    };
    let one = parse(&built.maps[0].file);
    let two = parse(&built.maps[1].file);
    let floor =
        |map: &MapFile, square: usize| (map.tiles[0].as_ref().unwrap()[square].word & 0xfff) as u16;
    assert_eq!(floor(&one, 0), 1, "square value 0 is the blank tile");
    let (entry_a, entry_b) = (floor(&one, 1), floor(&one, 2));
    assert!(entry_a >= 2 && entry_b >= 2 && entry_a != entry_b);
    assert_eq!(floor(&one, 3), entry_a, "equal tiles share one entry");
    assert_eq!(floor(&two, 0), entry_a, "across maps too");
    let entry_e = floor(&two, 1);
    assert!(![1, entry_a, entry_b].contains(&entry_e));
    assert_eq!(tile_pixels(&built.layer, entry_a), tile(30));
    assert_eq!(tile_pixels(&built.layer, entry_b), tile(40));
    assert_eq!(tile_pixels(&built.layer, entry_e), tile(60));
    // Without an under-floor the painted floor stays blank.
    let blank_map = {
        let vfs = mounted(&blank.layer, &scene.base);
        let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
        MapFile::parse_for(
            &vfs.read(&blank.maps[0].file).unwrap(),
            &catalog,
            GameProfile::Fallout2,
        )
        .unwrap()
    };
    assert!(
        blank_map.tiles[0]
            .as_ref()
            .unwrap()
            .iter()
            .all(|p| p.word & 0xfff == 1)
    );
    let report = blank.maps[0].backdrop.clone().unwrap();
    assert_eq!(
        (report.under_floor_tiles, report.under_floor_squares),
        (0, 0)
    );
    // From a ground's numbering.
    let ground = UnderFloor::from_ground(vec![tile(30)], &[0, map_builder::BLANK_SQUARE]);
    assert_eq!(ground.squares, [2, 1]);
    // Deterministic.
    let again = build_layer(&input(vec![
        layer_map(
            &scene,
            "synth",
            painted(Some(UnderFloor {
                tiles: vec![tile(30), tile(40), tile(50), tile(30)],
                squares: (0..10_000).map(|q| [0, 2, 3, 5][q % 4]).collect(),
            })),
        ),
        layer_map(
            &scene,
            "other",
            painted(Some(UnderFloor {
                tiles: vec![tile(30), tile(60)],
                squares: (0..10_000).map(|q| [2, 3][q % 2]).collect(),
            })),
        ),
    ]))
    .unwrap();
    assert_eq!(again.layer.files(), built.layer.files());
}

#[test]
fn under_floor_tiles_past_the_cap_merge_and_out_of_range_are_refused() {
    use map_builder::{UNDER_FLOOR_TILE_CAP, UnderFloor};
    let mut scene = town();
    let wall_hexes = walls(&scene);
    // 4,096 distinct tiles, each named by a square: more than the tile
    // list holds. The layer's cap (default 3,000) keeps the most used
    // ones and draws the rest with their nearest kept tile.
    let tiles: Vec<Vec<u8>> = (0..4_096u32)
        .map(|k| {
            let mut t = vec![0u8; 80 * 36];
            t[0] = (k % 251) as u8;
            t[1] = (k / 251) as u8;
            t
        })
        .collect();
    let squares: Vec<u16> = (0..10_000u16).map(|q| 2 + q % 4_096).collect();
    scene.options.backdrop = Some(BackdropBuild {
        wall_hexes: wall_hexes.clone(),
        under_floor: Some(UnderFloor { tiles, squares }),
    });
    let built = build_map(&scene.input()).unwrap();
    let report = built.backdrop.clone().unwrap();
    let cap = report.under_floor_cap.clone().unwrap();
    assert_eq!(cap.distinct, 4_096);
    assert_eq!(cap.requested, UNDER_FLOOR_TILE_CAP);
    assert_eq!(
        (cap.cap, cap.used),
        (UNDER_FLOOR_TILE_CAP, UNDER_FLOOR_TILE_CAP)
    );
    assert_eq!(cap.merged, 4_096 - UNDER_FLOOR_TILE_CAP);
    assert!(cap.merging() && cap.to_line().contains("merged 1096"));
    assert_eq!(report.under_floor_tiles, UNDER_FLOOR_TILE_CAP);
    // Every square still draws a tile (none blank), from the kept ones.
    assert_eq!(report.under_floor_squares, 10_000);
    let list = String::from_utf8(built.layer.files()["art/tiles/tiles.lst"].clone()).unwrap();
    assert!(list.lines().count() <= 4_096 - map_builder::UNDER_FLOOR_TILE_RESERVE);
    scene.options.backdrop = Some(BackdropBuild {
        wall_hexes,
        under_floor: Some(UnderFloor {
            tiles: vec![tile(30)],
            squares: (0..10_000).map(|q| if q == 7 { 3 } else { 2 }).collect(),
        }),
    });
    let error = build_map(&scene.input()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("under-floor square 7 names tile entry 3"),
        "{error}"
    );
}

#[test]
fn the_under_floor_cap_is_layer_wide_and_merges_the_least_used_tiles() {
    use map_builder::UnderFloor;
    let scene = town();
    let wall_hexes = walls(&scene);
    // Map one draws A on most squares and B on a few; map two A again and
    // C on a few. With a cap of 2 the layer keeps A (most used) and B
    // (first seen of the two used least) and draws C with its nearest.
    let near_a = {
        let mut t = tile(30);
        t[0] = 31;
        t
    };
    let first = UnderFloor {
        tiles: vec![tile(30), tile(40)],
        squares: (0..10_000)
            .map(|q| if q % 10 == 0 { 3 } else { 2 })
            .collect(),
    };
    let second = UnderFloor {
        tiles: vec![tile(30), near_a.clone()],
        squares: (0..10_000)
            .map(|q| if q % 10 == 0 { 3 } else { 2 })
            .collect(),
    };
    let painted = |under: UnderFloor| {
        Some(BackdropBuild {
            wall_hexes: wall_hexes.clone(),
            under_floor: Some(under),
        })
    };
    let input = |maps, cap| LayerInput {
        landing: None,
        layer_id: "synthetic-layer",
        layer_name: "Synthetic layer",
        base_files: &scene.base,
        critter_art: &scene.critter_art,
        maps,
        stairs: Vec::new(),
        options: LayerOptions {
            link_doors: false,
            under_floor_tile_cap: cap,
            ..LayerOptions::default()
        },
    };
    let maps = || {
        vec![
            layer_map(&scene, "synth", painted(first.clone())),
            layer_map(&scene, "other", painted(second.clone())),
        ]
    };
    let open = build_layer(&input(maps(), 10)).unwrap();
    let capped = build_layer(&input(maps(), 2)).unwrap();
    let report = |b: &map_builder::BuiltLayer, m: usize| b.maps[m].backdrop.clone().unwrap();
    let open_cap = report(&open, 0).under_floor_cap.unwrap();
    assert_eq!(
        (open_cap.distinct, open_cap.used, open_cap.merged),
        (3, 3, 0)
    );
    assert!(!open_cap.merging());
    let cap = report(&capped, 0).under_floor_cap.unwrap();
    assert_eq!((cap.distinct, cap.used, cap.cap, cap.merged), (3, 2, 2, 1));
    assert_eq!(report(&capped, 1).under_floor_cap, Some(cap));
    // Map two's C squares now draw A's entry: one tile for the whole map.
    assert_eq!(report(&capped, 1).under_floor_tiles, 1);
    assert_eq!(report(&capped, 1).under_floor_squares, 10_000);
    let vfs = mounted(&capped.layer, &scene.base);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let two = MapFile::parse_for(
        &vfs.read(&capped.maps[1].file).unwrap(),
        &catalog,
        GameProfile::Fallout2,
    )
    .unwrap();
    let floor = |square: usize| (two.tiles[0].as_ref().unwrap()[square].word & 0xfff) as u16;
    assert_eq!(floor(0), floor(1));
    assert_eq!(tile_pixels(&capped.layer, floor(0)), tile(30));
    // Deterministic.
    let again = build_layer(&input(maps(), 2)).unwrap();
    assert_eq!(again.layer.files(), capped.layer.files());
}

#[test]
fn extended_art_spills_scenery_past_4096_into_manifest_art_rows() {
    let mut scene = town();
    scene.base = base_files(10);
    // Fill base art/scenery/scenery.lst to 4,094 rows so adding 6 distinct
    // scenery sprites + the invisible blocker overflows plain 4,096 rows.
    let base_scenery: Vec<u8> = (0..4094)
        .flat_map(|row| format!("s{row:04}.frm\n").into_bytes())
        .collect();
    scene
        .base
        .insert("art/scenery/scenery.lst".into(), base_scenery);

    scene.art.clear();
    scene.placements.clear();
    for i in 0..6u8 {
        scene.art.push(map_builder::ArtImage {
            category: map_builder::ArtCategory::Scenery,
            width: 4,
            height: 4,
            pixels: vec![10 + i; 16],
            shift: [0, 0],
            source: format!("prop_{i}.nif"),
        });
        scene.placements.push(map_builder::Placement {
            art: usize::from(i),
            hex: 20_100 + i32::from(i) * 4,
            displacement: [0, 0],
            role: map_builder::Role::Scenery,
            reference: format!("test.esm:{:06x}", 0x100 + u32::from(i)),
            blocking: false,
        });
    }
    scene.options.backdrop = Some(BackdropBuild {
        wall_hexes: Vec::new(),
        under_floor: None,
    });

    // With extended_art off, the 4,096 FID cap refuses the build.
    scene.options.extended_art = false;
    let err = build_map(&scene.input()).unwrap_err();
    assert!(
        matches!(
            err,
            map_builder::BuildError::FidBudget {
                category: "scenery",
                ..
            }
        ),
        "expected scenery FidBudget error, got {err:?}"
    );

    // With extended_art on, rows 4096+ spill cleanly into [[art]] with extended FIDs.
    scene.options.extended_art = true;
    let built = build_map(&scene.input()).expect("extended_art spills scenery cleanly");
    let scenery_lst = built
        .layer
        .files()
        .get("art/scenery/scenery.lst")
        .expect("scenery.lst shipped");
    assert_eq!(
        vault_formats::LstTable::parse(scenery_lst, vault_formats::LstKind::Art)
            .unwrap()
            .entries()
            .len(),
        4096
    );
    let spilled: Vec<_> = built
        .layer
        .manifest()
        .art
        .iter()
        .filter(|a| a.category == 2)
        .collect();
    assert_eq!(
        spilled.len(),
        5,
        "4094 base + 6 props + 1 blocker = 4101 rows -> 5 spilled [[art]] entries: {spilled:?}"
    );
    assert_eq!(spilled[0].index, 4096);
    assert_eq!(spilled[4].index, 4100);

    // Verify layer round-trip (ArtCatalog + extended FIDs + ModLayer::write).
    map_builder::verify_layer(&built.layer, &scene.base)
        .expect("verify_layer resolves extended FIDs");
    let dir = std::env::temp_dir().join(format!("mb-extended-art-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    built
        .layer
        .write(&dir)
        .expect("ModLayer::write validates spilled [[art]]");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn seamless_borders_stamp_spec025_cardinal_strips_blank_skirts_and_pass_verify_links() {
    let mut scene = town();
    scene.base = base_files(10);
    // Clear the small central 40..60 navmesh so flat slope walkability covers
    // the full 45..=155 × 45..=154 camera box right up to the border strips.
    for cell in &mut scene.cells {
        cell.navmeshes.clear();
    }
    // Two maps stacked North (151) / South (152), joined along map 151's South
    // edge (row 155) and map 152's North edge (row 44) (base_files has [Map 150]).
    let mut north = layer_map(&scene, "ovnorth", None);
    north.options.seamless_borders = vec![map_builder::SeamlessBorder {
        side: map_builder::CardinalSide::South,
        to_map: 152,
        to_elevation: 0,
    }];
    let mut south = layer_map(&scene, "ovsouth", None);
    south.options.seamless_borders = vec![map_builder::SeamlessBorder {
        side: map_builder::CardinalSide::North,
        to_map: 151,
        to_elevation: 0,
    }];
    let input = LayerInput {
        landing: None,
        layer_id: "seamless-test",
        layer_name: "Seamless test",
        base_files: &scene.base,
        critter_art: &scene.critter_art,
        maps: vec![north, south],
        stairs: Vec::new(),
        options: LayerOptions {
            link_doors: false,
            write_maps_txt: true,
            ..LayerOptions::default()
        },
    };
    let built = build_layer(&input).expect("seamless 2-map layer builds and passes verify_links");
    assert_eq!(built.links.links, 2);
    assert!(
        built.links.one_way.is_empty(),
        "expected reciprocal seamless links, got {:?}",
        built.links.one_way
    );
    assert!(built.links.grids >= 2);
    for map in &built.maps {
        assert_eq!(
            map.elevations[0].components.leaked, 0,
            "sealing border leaked on {}",
            map.file
        );
    }

    // Verify [[seamless_edges]] round-trips through vault-formats ModManifest::parse.
    let toml = built.layer.manifest_text().unwrap();
    assert!(
        toml.contains("[[seamless_edges]]")
            && toml.contains("side = \"south\"")
            && toml.contains("side = \"north\""),
        "expected [[seamless_edges]] in manifest:\n{toml}"
    );
    let parsed_manifest = vault_formats::mod_manifest::ModManifest::parse(&toml)
        .expect("ModManifest::parse accepts [[seamless_edges]]");
    assert_eq!(parsed_manifest.maps.len(), 2);

    // Inspect both maps' exit strips (`to_hex == 0`) and blank outer skirts.
    let vfs = mounted(&built.layer, &scene.base);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let map0 = MapFile::parse_for(
        &vfs.read(&built.maps[0].file).unwrap(),
        &catalog,
        GameProfile::Fallout2,
    )
    .unwrap();
    let map1 = MapFile::parse_for(
        &vfs.read(&built.maps[1].file).unwrap(),
        &catalog,
        GameProfile::Fallout2,
    )
    .unwrap();

    let count_strip = |map: &MapFile, side: map_builder::CardinalSide, dest: i32| {
        map.objects.elevations[0]
            .iter()
            .filter(|o| {
                o.hex.is_some_and(|h| side.contains_strip_hex(h))
                    && matches!(
                        o.state,
                        vault_formats::map::ObjectState::Other {
                            detail: vault_formats::map::ObjectDetail::ExitGrid {
                                map: m,
                                hex: 0,
                                elevation: 0,
                                ..
                            },
                            ..
                        } if m == dest
                    )
            })
            .count()
    };
    assert!(
        count_strip(&map0, map_builder::CardinalSide::South, 152) > 0,
        "expected South row-155 to_hex=0 strip on map 151"
    );
    assert!(
        count_strip(&map1, map_builder::CardinalSide::North, 151) > 0,
        "expected North row-44 to_hex=0 strip on map 152"
    );

    // Outer skirt floor squares beyond the joined borders are TilePair::BLANK.
    let tiles0 = map0.tiles[0].as_ref().unwrap();
    let tiles1 = map1.tiles[0].as_ref().unwrap();
    for sq in 0..10_000usize {
        if map_builder::CardinalSide::South.is_outside_skirt_square(sq) {
            assert_eq!(tiles0[sq], vault_formats::map::TilePair::BLANK);
        }
        if map_builder::CardinalSide::North.is_outside_skirt_square(sq) {
            assert_eq!(tiles1[sq], vault_formats::map::TilePair::BLANK);
        }
    }
}
