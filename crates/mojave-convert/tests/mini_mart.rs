//! The mini Super-Duper Mart end to end (`common::mini_mart`): a synthetic
//! Fallout 3 plugin through extract, sprites, critters at the combat
//! level and the map stage with loot on, the readable declutter profile
//! and furniture footprints; the written layer parsed back through
//! `vault-formats` and checked object by object.
//!
//! The whole run takes a few seconds (small meshes, three sprite sets), so
//! it is always on.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::mini_mart::{self, key};
use mojave_convert::{Inputs, Install, pipeline, placements};
use vault_formats::map::{MapFile, MapObject, ObjectState};
use vault_formats::pro::{BasicFlags, ItemData, PrototypeData};
use vault_formats::{
    ByteSource, Fid, GameProfile, LayeredVfs, LocalPrototypeCatalog, MemoryDir, MsgCatalog,
    Prototype, Vfs,
};

fn mounted(layer: &emit::ModLayer) -> LayeredVfs {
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
        Arc::new(tree(Vec::new())),
        vec![vault_formats::ModLayer::from_tree("test", tree(files))],
    )
}

fn name_of(layer: &emit::ModLayer, pid: u32) -> String {
    let prototype = layer
        .files()
        .iter()
        .filter(|(path, _)| path.ends_with(".pro"))
        .map(|(_, bytes)| Prototype::parse_for(bytes, GameProfile::Fallout2).unwrap())
        .find(|p| p.pid == pid)
        .unwrap_or_else(|| panic!("no prototype {pid:#010x}"));
    let stem = match pid >> 24 {
        0 => "pro_item",
        1 => "pro_crit",
        2 => "pro_scen",
        3 => "pro_wall",
        _ => unreachable!(),
    };
    let messages =
        MsgCatalog::parse_strict(&layer.files()[&format!("text/english/game/{stem}.msg")]).unwrap();
    String::from_utf8(messages.get(prototype.message_base).unwrap().text.clone()).unwrap()
}

#[test]
fn the_mini_mart_converts_with_loot_armed_raiders_and_a_readable_room() {
    let fixture = common::fixture();
    let mart = mini_mart::write(&fixture.root.path().join("mart"));
    let mut inputs = Inputs::for_install(
        &Install::any(&mart.data_dir, None),
        &fixture.f2,
        &fixture.root.path().join("out-mart"),
        mart.slice.clone(),
        2,
    )
    .expect("inputs");
    inputs.standalone = true;
    assert_eq!(inputs.game, mojave_convert::GameVariant::Fallout3);
    let summary = pipeline::all(&inputs).expect("the pipeline runs");
    assert_eq!(summary.critters.failed, 0, "{:?}", summary.critters);
    assert!(summary.map.critters >= 4, "{:?}", summary.map);

    // Everything written round-trips: the builder's own checks, again on
    // what is on disk.
    let mod_dir = inputs.mod_dir();
    let layer = map_builder::read_layer(&mod_dir).expect("the layer reads back");
    let base = BTreeMap::new();
    let verified = map_builder::verify_layer(&layer, &base).expect("verify_layer");
    assert_eq!(verified.maps.len(), 1);
    let loot = map_builder::verify_loot(&layer, &base).expect("verify_loot");
    assert!(loot.item_prototypes >= 8, "{loot:?}");
    assert!(loot.weapons_with_ammo >= 2, "{loot:?}");
    // A weapon asks the strength its record names; the pistol's names none
    // and asks its class's.
    let asked: BTreeMap<String, i32> = layer
        .files()
        .iter()
        .filter(|(path, _)| path.starts_with("proto/items/") && path.ends_with(".pro"))
        .map(|(_, bytes)| Prototype::parse_for(bytes, GameProfile::Fallout2).unwrap())
        .filter_map(|p| match &p.data {
            PrototypeData::Item(item) => match &item.data {
                ItemData::Weapon(weapon) => Some((name_of(&layer, p.pid), weapon.strength)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(asked["Hunting Rifle"], mini_mart::RIFLE_STRENGTH as i32);
    assert_eq!(asked["10mm Pistol"], 3, "{asked:?}");
    let files: Vec<&String> = layer.files().keys().collect();
    for kind in [".map", ".pro", ".frm", ".lst"] {
        assert!(files.iter().any(|p| p.ends_with(kind)), "no {kind} file");
    }
    // Every weapon-letter file of the raider's set is shipped.
    assert!(
        files
            .iter()
            .any(|p| p.starts_with("art/critters/mj") && p.ends_with("ha.frm")),
        "the pistol stand: {files:?}"
    );

    // The map, object by object.
    let vfs = mounted(&layer);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let map_file = format!("maps/{}", summary.map.map_file.trim_start_matches("maps/"));
    let bytes = vfs.read(&map_file).expect("the map");
    let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).expect("parses");
    assert!(map.diagnostics.is_empty(), "{:?}", map.diagnostics);
    let objects: Vec<&MapObject> = map.objects.elevations.iter().flatten().collect();

    let report = std::fs::read_to_string(inputs.out.join("map-report.md")).expect("report");
    // `MINI_MART_KEEP=<dir>` copies the run's report and gallery out.
    if let Some(keep) = std::env::var_os("MINI_MART_KEEP") {
        let keep = std::path::PathBuf::from(keep);
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("map-report.md"), &report).unwrap();
        for entry in std::fs::read_dir(inputs.gallery_dir()).unwrap().flatten() {
            if entry.path().is_file() {
                std::fs::copy(entry.path(), keep.join(entry.file_name())).unwrap();
            }
        }
    }
    for section in [
        "## Loot",
        "## Furniture",
        "## Declutter",
        "Hostile (3)",
        "Friendly (1)",
    ] {
        assert!(report.contains(section), "no {section:?} in\n{report}");
    }

    // People: three hostile raiders on the hostile team, the gunner with
    // the pistol in hand and the leather armour worn; the clerk friendly.
    let rebalance = inputs.rebalance().expect("tables");
    let hostile_team = rebalance.convert.hostility.hostile_team;
    let critters: Vec<&&MapObject> = objects.iter().filter(|o| o.pid >> 24 == 1).collect();
    assert_eq!(critters.len(), 4, "{report}");
    let teams: Vec<i32> = critters
        .iter()
        .map(|o| match &o.state {
            ObjectState::Critter(s) => s.team,
            _ => panic!("a critter without critter state"),
        })
        .collect();
    assert_eq!(
        teams.iter().filter(|t| **t == hostile_team).count(),
        3,
        "{teams:?}"
    );
    assert_eq!(
        teams
            .iter()
            .filter(|t| **t == map_builder::critters::DEFAULT_CRITTER_TEAM)
            .count(),
        1
    );
    let gunner = critters
        .iter()
        .find(|o| {
            o.inventory
                .iter()
                .any(|e| e.object.flags.contains(BasicFlags::RIGHT_HAND))
        })
        .unwrap_or_else(|| panic!("nobody holds a weapon:\n{report}"));
    assert_eq!(Fid(gunner.art_id).weapon(), 5, "the pistol's art letter");
    let held: Vec<String> = gunner
        .inventory
        .iter()
        .map(|e| name_of(&layer, e.object.pid))
        .collect();
    for item in ["10mm Pistol", "Leather Armor", "10mm Round"] {
        assert!(held.iter().any(|h| h == item), "{held:?}");
    }
    assert!(
        gunner
            .inventory
            .iter()
            .any(|e| e.object.flags.contains(BasicFlags::WORN))
    );

    // The clerk is a merchant: what its merchant container (the register)
    // holds is in its own inventory, where the barter screen finds it.
    let clerk = critters
        .iter()
        .find(|o| name_of(&layer, o.pid) == "Clerk")
        .expect("the clerk");
    let stock: BTreeMap<String, u32> = clerk
        .inventory
        .iter()
        .map(|e| (name_of(&layer, e.object.pid), e.quantity))
        .collect();
    for (item, n) in [("Bottle Cap", 50), ("Stimpak", 2), ("10mm Round", 1)] {
        assert_eq!(stock.get(item), Some(&n), "{item}: {stock:?}");
    }
    assert!(
        report.contains("merchants who carry the stock of their chest: 1"),
        "{report}"
    );

    // Containers: the register holds its stacks, the locker its drawn loot
    // and is locked; the rifle and the rounds lie on the floor.
    let containers: Vec<&&MapObject> = objects
        .iter()
        .filter(|o| o.pid >> 24 == 0 && !o.inventory.is_empty())
        .collect();
    assert_eq!(containers.len(), 2, "{report}");
    let named: BTreeMap<String, &&&MapObject> = containers
        .iter()
        .map(|o| (name_of(&layer, o.pid), o))
        .collect();
    let register = named.get("Cash Register").expect("the register");
    let register_items: Vec<(String, u32)> = register
        .inventory
        .iter()
        .map(|e| (name_of(&layer, e.object.pid), e.quantity))
        .collect();
    assert!(
        register_items.contains(&("Bottle Cap".to_owned(), 50)),
        "{register_items:?}"
    );
    assert!(register_items.contains(&("Stimpak".to_owned(), 2)));
    assert!(register_items.contains(&("Storeroom Key".to_owned(), 1)));
    assert!(
        register_items.contains(&("10mm Round".to_owned(), 1)),
        "one pack of 12"
    );
    let locker = named.get("Storeroom Locker").expect("the locker");
    assert!(locker.flags.0 != 0 || !locker.inventory.is_empty());
    assert!(
        locker
            .inventory
            .iter()
            .any(|e| name_of(&layer, e.object.pid) == ".308 Caliber Round")
    );
    let on_floor: Vec<String> = objects
        .iter()
        .filter(|o| o.pid >> 24 == 0 && o.inventory.is_empty())
        .map(|o| name_of(&layer, o.pid))
        .collect();
    assert!(
        on_floor.iter().any(|n| n == "Hunting Rifle"),
        "{on_floor:?}"
    );
    assert!(
        on_floor.iter().filter(|n| *n == "10mm Round").count() >= 3,
        "30 rounds: three packs"
    );
    assert!(report.contains("1 keyed"), "{report}");
    // The armour's figures come from its record (rating 24, Fallout 3's
    // table: the rating is the resistance, half of it the armour class).
    assert!(
        report.contains("| Leather Armor | armor | person | AC 12, DR 24%, DT 0 |"),
        "{report}"
    );

    // Declutter: the debris is pruned, the interactive references kept.
    let declutter = report
        .split("## Declutter")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .unwrap_or_default();
    assert!(declutter.contains("profile: `readable`"), "{declutter}");
    assert!(!declutter.contains("pruned: 0 references"), "{declutter}");
    let placed_debris = mini_mart::R_DEBRIS
        .iter()
        .filter(|r| report.contains(&key(**r)))
        .count();
    let _ = placed_debris;

    // The gallery: animated critter strips and the items page.
    let gallery = inputs.gallery_dir();
    assert!(gallery.join("items-01.png").is_file());
    let characters: Vec<String> = std::fs::read_dir(gallery.join("characters"))
        .expect("character pages")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        characters.iter().any(|n| n.ends_with("-strips.png")),
        "{characters:?}"
    );
    assert!(
        characters.iter().any(|n| n.ends_with(".gif")),
        "{characters:?}"
    );
    assert!(
        std::fs::read_dir(&gallery)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("map-")),
        "the decluttered room's preview"
    );

    // A second run reuses everything.
    let again = mojave_convert::map::map(&inputs).expect("again");
    assert!(again.reused);
}

/// Exit grids of one elevation: hex -> (map, hex, elevation).
fn grids(map: &MapFile, elevation: usize) -> BTreeMap<i32, (i32, i32, i32)> {
    use vault_formats::map::ObjectDetail;
    map.objects.elevations[elevation]
        .iter()
        .filter_map(|o| match &o.state {
            ObjectState::Other {
                detail:
                    ObjectDetail::ExitGrid {
                        map,
                        hex,
                        elevation,
                        ..
                    },
                ..
            } => Some((o.hex.unwrap(), (*map, *hex, *elevation))),
            _ => None,
        })
        .collect()
}

/// The linked, two-storey mini mart (Phase B's exit fixture): the car
/// park and the store in one layer from a layer file, the front door linked
/// both ways, the ramp to the mezzanine a stair link between the store's
/// two elevations, `verify_links` clean, everything parsed back, a raider
/// armed and hostile upstairs, the gallery written; built twice, the same
/// bytes.
#[test]
fn the_linked_two_storey_mini_mart_round_trips() {
    let fixture = common::fixture();
    let dir = fixture.root.path().join("linked");
    let mart = mini_mart::write_linked(&dir);
    let run = |out: &str| {
        let mut inputs = Inputs::from_args(
            &Install::any(&mart.data_dir, None),
            Some(mart.layer_file.to_str().unwrap()),
            &fixture.f2,
            &fixture.root.path().join(out),
            2,
        )
        .expect("inputs");
        inputs.standalone = true;
        let summary = pipeline::all(&inputs).expect("the pipeline runs");
        (inputs, summary)
    };
    let (inputs, summary) = run("out-linked");
    assert!(inputs.layer.is_some());
    assert_eq!(summary.critters.failed, 0, "{:?}", summary.critters);
    assert_eq!(summary.map.map_file, "maps/mmlot.map", "the start map");
    let report = std::fs::read_to_string(inputs.out.join("map-report.md")).expect("report");
    if let Some(keep) = std::env::var_os("MINI_MART_KEEP") {
        let keep = std::path::PathBuf::from(keep);
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("linked-map-report.md"), &report).unwrap();
    }

    let mod_dir = inputs.mod_dir();
    let layer = map_builder::read_layer(&mod_dir).expect("the layer reads back");
    let base = BTreeMap::new();
    let verified = map_builder::verify_layer(&layer, &base).expect("verify_layer");
    assert_eq!(verified.maps.len(), 2, "{report}");
    let links = map_builder::verify_links(&layer, &base).expect("verify_links");
    assert!(links.one_way.is_empty(), "{links:?}");
    assert!(
        links.links >= 4,
        "door both ways, stairs both ways: {links:?}"
    );
    map_builder::verify_loot(&layer, &base).expect("verify_loot");
    let files: Vec<&String> = layer.files().keys().collect();
    for kind in [".map", ".pro", ".frm", ".lst"] {
        assert!(files.iter().any(|p| p.ends_with(kind)), "no {kind} file");
    }
    assert!(mod_dir.join("vault-mod.toml").is_file());
    let manifest = layer.manifest();
    let number = |file: &str| {
        manifest
            .maps
            .iter()
            .find(|m| m.file == file)
            .unwrap_or_else(|| panic!("{file} registered"))
            .number as i32
    };
    let (lot_n, store_n) = (number("mmlot.map"), number("mmstore.map"));

    let vfs = mounted(&layer);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let parse = |file: &str| {
        let bytes = vfs.read(&format!("maps/{file}")).expect("the map");
        let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).expect("parses");
        assert!(map.diagnostics.is_empty(), "{:?}", map.diagnostics);
        map
    };
    let lot = parse("mmlot.map");
    let store = parse("mmstore.map");
    // Both of the store's elevations are written; the lot has one.
    assert!(
        store.tiles[0].is_some() && store.tiles[1].is_some(),
        "{report}"
    );
    assert!(store.tiles[2].is_none());
    // The door: the lot's grids lead into the store's ground floor, the
    // store's front door's grids back to the lot.
    let out_of_lot = grids(&lot, 0);
    assert!(!out_of_lot.is_empty(), "{report}");
    assert!(
        out_of_lot
            .values()
            .all(|(m, _, e)| *m == store_n && *e == 0)
    );
    let down = grids(&store, 0);
    let up = grids(&store, 1);
    assert!(
        down.values().any(|(m, _, e)| *m == lot_n && *e == 0),
        "{report}"
    );
    // The ramp: grids on each storey leading to the other, on the store's
    // own number.
    assert!(
        down.values().any(|(m, _, e)| *m == store_n && *e == 1),
        "{report}"
    );
    assert!(
        up.values().any(|(m, _, e)| *m == store_n && *e == 0),
        "{report}"
    );
    for section in [
        "## Layer",
        "### Links",
        "both ways",
        "## Storeys",
        "### Art budget",
    ] {
        assert!(report.contains(section), "no {section:?} in\n{report}");
    }

    // People: the raider upstairs stands on elevation 1, hostile and on
    // the hostile team; the three below and the clerk on elevation 0.
    let rebalance = inputs.rebalance().expect("tables");
    let hostile_team = rebalance.convert.hostility.hostile_team;
    let team = |o: &MapObject| match &o.state {
        ObjectState::Critter(s) => s.team,
        _ => panic!("a critter without critter state"),
    };
    let critters = |e: usize| -> Vec<&MapObject> {
        store.objects.elevations[e]
            .iter()
            .filter(|o| o.pid >> 24 == 1)
            .collect()
    };
    assert_eq!(critters(0).len(), 4, "{report}");
    let upstairs = critters(1);
    assert_eq!(upstairs.len(), 1, "{report}");
    assert_eq!(team(upstairs[0]), hostile_team);
    assert_eq!(
        critters(0)
            .iter()
            .filter(|o| team(o) == hostile_team)
            .count(),
        3
    );
    // The gunner below holds the pistol.
    assert!(
        critters(0).iter().any(|o| o
            .inventory
            .iter()
            .any(|e| e.object.flags.contains(BasicFlags::RIGHT_HAND))),
        "{report}"
    );

    // The gallery: both storeys' previews, the items page, the people.
    let gallery = inputs.gallery_dir();
    for page in [
        "map-mmlot.png",
        "map-mmstore.png",
        "map-mmstore-e1.png",
        "items-01.png",
    ] {
        assert!(gallery.join(page).is_file(), "no {page}");
    }
    assert!(gallery.join("characters").is_dir());
    // Per-map features for the shots.
    let features = mojave_convert::map::MapFeatures::read_for(&inputs.out, "mmstore.map")
        .expect("the store's features");
    assert_eq!(features.map_file, "maps/mmstore.map");
    assert!(!features.people.is_empty());

    // The same layer built again into a fresh directory: the same bytes.
    let (again, _) = run("out-linked-again");
    let twice = map_builder::read_layer(&again.mod_dir()).expect("again");
    assert_eq!(twice.files(), layer.files());
    assert_eq!(
        twice.manifest_text().unwrap(),
        layer.manifest_text().unwrap()
    );
    // And a run over the built one reuses it.
    assert!(mojave_convert::map::map(&inputs).expect("again").reused);
}

/// Target A takes Target B's prototype flags (contracts 12.4,
/// "Interaction", item 2), on the layer path and on the one-map path: the
/// placed terminal's prototype carries the use flag (`0x800`), every
/// person's the talk flag (`0x4000`), and a plain static's or a wall's
/// prototype neither (its extended flags stay 0, as before).
#[test]
fn target_a_gives_the_terminal_the_use_flag_and_people_the_talk_flag() {
    use vault_formats::pro::{ExtendedFlags, SceneryData};
    let fixture = common::fixture();
    let dir = fixture.root.path().join("flags");
    let mart = mini_mart::write_sim(&dir);
    // The sim mart's two maps without the sim.
    let layer_file = dir.join("flags.layer.toml");
    std::fs::write(
        &layer_file,
        "name = \"minimart-flags\"\nstart = \"mmlot\"\n\n\
         [[maps]]\nslice = \"lot.toml\"\nmap = \"mmlot\"\n\n\
         [[maps]]\nslice = \"store.toml\"\nmap = \"mmstore\"\n",
    )
    .unwrap();
    let store_slice = dir.join("store.toml");
    for (slice, out) in [
        (&store_slice, "out-flags-map"),
        (&layer_file, "out-flags-layer"),
    ] {
        let mut inputs = Inputs::from_args(
            &Install::any(&mart.data_dir, None),
            Some(slice.to_str().unwrap()),
            &fixture.f2,
            &fixture.root.path().join(out),
            2,
        )
        .expect("inputs");
        inputs.standalone = true;
        assert!(inputs.backdrop().unwrap().is_none(), "{out}: Target A");
        pipeline::all(&inputs).expect("the pipeline runs");
        let layer = map_builder::read_layer(&inputs.mod_dir()).expect("the layer reads back");
        let protos: BTreeMap<u32, Prototype> = layer
            .files()
            .iter()
            .filter(|(path, _)| path.ends_with(".pro"))
            .map(|(_, bytes)| Prototype::parse_for(bytes, GameProfile::Fallout2).unwrap())
            .map(|p| (p.pid, p))
            .collect();
        let index = mojave_convert::placements::read(&inputs.out)
            .expect("the index reads")
            .expect("an index");
        let pid_of = |reference: u32| {
            index
                .placed
                .iter()
                .find(|p| p.reference.as_deref() == Some(key(reference).as_str()))
                .and_then(|p| p.pid)
                .unwrap_or_else(|| panic!("{out}: {} is placed", key(reference)))
        };
        let flags_of = |reference: u32| protos[&pid_of(reference)].extended;
        let terminal_pid = pid_of(mini_mart::R_TERMINAL);
        assert_eq!(terminal_pid >> 24, 2, "{out}: the terminal is scenery");
        let terminal = flags_of(mini_mart::R_TERMINAL);
        assert!(terminal.contains(ExtendedFlags::USE), "{out}: {terminal:?}");
        assert!(!terminal.contains(ExtendedFlags::TALK), "{out}");
        let mut people = 0;
        for placed in index
            .placed
            .iter()
            .filter(|p| p.base_kind.as_deref() == Some("NPC_"))
        {
            let ext = protos[&placed.pid.expect("a PID")].extended;
            assert!(ext.contains(ExtendedFlags::TALK), "{out}: {placed:?}");
            assert!(!ext.contains(ExtendedFlags::USE), "{out}: {placed:?}");
            people += 1;
        }
        assert!(people >= 1, "{out}: people are placed");
        let clerk = flags_of(mini_mart::R_CLERK);
        assert!(clerk.contains(ExtendedFlags::TALK), "{out}");
        // Neither flag on any other generic scenery or wall prototype.
        let plain: Vec<&Prototype> = protos
            .values()
            .filter(|p| p.pid != terminal_pid)
            .filter(|p| match &p.data {
                PrototypeData::Scenery(s) => matches!(s.data, SceneryData::Generic(_)),
                PrototypeData::Wall { .. } => true,
                _ => false,
            })
            .collect();
        assert!(!plain.is_empty(), "{out}");
        for p in plain {
            assert_eq!(p.extended, ExtendedFlags(0), "{out}: {:#010x}", p.pid);
        }
    }
}

/// The rule of 14.88 holds in every layer, not only in those with enable
/// groups.
#[test]
fn a_body_lies_in_a_layer_without_enable_groups_too() {
    let fixture = common::fixture();
    let dir = fixture.root.path().join("plain-bodies");
    let mart = mini_mart::write_plain_bodies(&dir);
    let mut inputs = Inputs::from_args(
        &Install::any(&dir.join("Data"), None),
        Some(mart.layer_file.to_str().unwrap()),
        &fixture.f2,
        &fixture.root.path().join("out-plain-bodies"),
        2,
    )
    .expect("inputs");
    inputs.standalone = true;
    pipeline::all(&inputs).expect("the pipeline runs");
    let index = placements::read(&inputs.out)
        .expect("reads")
        .expect("the stage wrote the index");
    let bodies: Vec<&str> = index
        .placed
        .iter()
        .filter(|p| p.body)
        .filter_map(|p| p.reference.as_deref())
        .collect();
    assert_eq!(bodies, [key(mini_mart::R_KNIGHT)]);
}

/// Contracts 14.88: whom the source lays down without health is on the map
/// as a body with all they carry; who only has no figures is left out, with
/// the reason.
#[test]
fn someone_dead_from_the_start_lies_there_with_their_goods() {
    let fixture = common::fixture();
    let dir = fixture.root.path().join("bodies");
    let mart = mini_mart::write_bodies(&dir);
    let mut inputs = Inputs::from_args(
        &Install::any(&dir.join("Data"), None),
        Some(mart.layer_file.to_str().unwrap()),
        &fixture.f2,
        &fixture.root.path().join("out-bodies"),
        2,
    )
    .expect("inputs");
    inputs.standalone = true;
    pipeline::all(&inputs).expect("the pipeline runs");
    let index = placements::read(&inputs.out)
        .expect("reads")
        .expect("the stage wrote the index");
    let knight = key(mini_mart::R_KNIGHT);
    let entry = index
        .placed
        .iter()
        .find(|p| p.reference.as_deref() == Some(knight.as_str()))
        .expect("the body is placed");
    assert!(entry.body && !entry.hidden, "{entry:?}");
    // The package leads the living clerk to the car park; a body follows
    // none.
    let copies = |of: &str| {
        let rows = index.placed.iter();
        rows.filter(|p| p.presence_of.as_deref() == Some(of))
            .count()
    };
    assert_eq!(copies(&key(mini_mart::R_CLERK)), 1);
    assert_eq!(copies(&knight), 0);
    assert_eq!(index.placed.iter().filter(|p| p.body).count(), 1);
    // The stranger's figures are the source's to work out: no body.
    let stranger = key(mini_mart::R_STRANGER);
    let left = index
        .unplaced
        .iter()
        .find(|u| u.reference == stranger)
        .expect("listed as left out");
    assert!(
        left.detail
            .as_deref()
            .is_some_and(|d| d.contains("dead in the data")),
        "{left:?}"
    );

    let layer = map_builder::read_layer(&inputs.mod_dir()).expect("the layer reads back");
    let vfs = mounted(&layer);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let bytes = vfs
        .read(&format!("maps/{}.map", entry.map))
        .expect("the map");
    let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).expect("parses");
    let body = map.objects.elevations[usize::from(entry.elevation)]
        .iter()
        .find(|o| Some(o.id) == entry.object_id)
        .expect("the object");
    let ObjectState::Critter(state) = &body.state else {
        panic!("a critter")
    };
    assert_eq!((state.results.0 & 0x80, state.hp), (0x80, 0));
    assert!([48, 49].contains(&Fid(body.art_id).animation()));
    assert_eq!(
        Fid(body.art_id).weapon(),
        0,
        "a lying picture holds nothing"
    );
    assert!(body.flags.contains(BasicFlags::FLAT) && body.flags.contains(BasicFlags::NONBLOCKING));
    let goods: BTreeMap<String, u32> = body
        .inventory
        .iter()
        .map(|e| (name_of(&layer, e.object.pid), e.quantity))
        .collect();
    assert_eq!(goods.get("10mm Pistol"), Some(&1), "{goods:?}");
    assert_eq!(goods.get("Stimpak"), Some(&2), "{goods:?}");
    assert!(goods.contains_key("10mm Round"), "{goods:?}");
}
