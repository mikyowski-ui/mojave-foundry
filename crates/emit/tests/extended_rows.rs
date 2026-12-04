//! Extended art identifiers, `[[art]]`, `[[protos]]` and `[[tile_remap]]`
//! rows, the `VTLX` sidecar and art list spill, checked against the
//! engine's own `vault_formats::{fid, mod_manifest, tile_remap}` at the pin
//! and its brief's vectors (`docs/extended-art-namespaces.md` section 7).

use emit::{ArtList, EmitError, ModLayer, art_fid, tile_remap};
use vault_formats::mod_manifest::{ArtRegistration, ModManifest, ModRegistry};
use vault_formats::pro::Category;
use vault_formats::{ArtCatalog, Fid, LstKind, LstTable, TileRemap};

fn layer() -> ModLayer {
    ModLayer::new("rows-test", "Rows test", "0.1.0").unwrap()
}

/// A synthetic art list of `rows` lines `s0000.frm`, `s0001.frm`, ...
fn list(rows: usize) -> Vec<u8> {
    (0..rows)
        .flat_map(|row| format!("s{row:04}.frm\n").into_bytes())
        .collect()
}

#[test]
fn art_fid_matches_the_brief_vectors() {
    // Vector A: plain below 4096, extended from it.
    assert_eq!(art_fid(2, 0).unwrap(), Fid(0x0200_0000));
    assert_eq!(art_fid(2, 5).unwrap(), Fid(0x0200_0005));
    assert_eq!(art_fid(2, 4095).unwrap(), Fid(0x0200_0FFF));
    assert_eq!(art_fid(2, 4096).unwrap(), Fid(0x8200_1000));
    assert_eq!(art_fid(2, 4099).unwrap(), Fid(0x8200_1003));
    // Vector C: items row 4100.
    assert_eq!(art_fid(0, 4100).unwrap(), Fid(0x8000_1004));
    assert_eq!(art_fid(10, 0x00FF_FFFF).unwrap(), Fid(0x8AFF_FFFF));
    // As Fid::extended lays it out.
    assert_eq!(
        art_fid(3, 70_000).unwrap(),
        Fid::extended(3, 70_000).unwrap()
    );
    // Critters and heads stay plain and capped.
    assert_eq!(art_fid(1, 4095).unwrap(), Fid(0x0100_0FFF));
    assert_eq!(art_fid(8, 7).unwrap(), Fid(0x0800_0007));
    for (category, row) in [(1, 4096), (8, 4096), (11, 0), (2, 0x0100_0000)] {
        assert!(
            matches!(art_fid(category, row), Err(EmitError::Art(_))),
            "{category} {row}"
        );
    }
    // The engine's canonical identifier over a 4,100-row scenery list.
    let mut catalog = ArtCatalog::default();
    catalog.insert(2, LstTable::parse(&list(4100), LstKind::Art).unwrap());
    for row in [0, 5, 4095, 4096, 4099] {
        assert_eq!(
            Some(art_fid(2, row).unwrap()),
            catalog.canonical_fid(2, row)
        );
        let path = catalog.path(art_fid(2, row).unwrap()).unwrap();
        assert_eq!(path, format!("art/scenery/s{row:04}.frm"));
    }
}

#[test]
fn tile_remap_bytes_match_vector_e_and_refuse_bad_rows() {
    assert_eq!(
        tile_remap::bytes(&[(4000, 5000)]).unwrap(),
        [
            0x56, 0x54, 0x4C, 0x58, 0x00, 0x01, 0x00, 0x01, 0x0F, 0xA0, 0x00, 0x00, 0x13, 0x88
        ]
    );
    // Any order in, ascending out.
    let bytes = tile_remap::bytes(&[(9, 0x00FF_FFFF), (0, 7), (4095, 4096)]).unwrap();
    assert_eq!(bytes.len(), 8 + 6 * 3);
    let remap = TileRemap::parse(&bytes).unwrap();
    assert_eq!(remap.entries(), [(0, 7), (9, 0x00FF_FFFF), (4095, 4096)]);
    // Every local index but the blank tile: 4,095 entries, 8 + 6N bytes.
    let all: Vec<(u16, u32)> = (0..=4095u16)
        .filter(|local| *local != 1)
        .map(|local| (local, 10_000 + u32::from(local)))
        .collect();
    let bytes = tile_remap::bytes(&all).unwrap();
    assert_eq!(bytes.len(), 8 + 6 * 4095);
    assert_eq!(TileRemap::parse(&bytes).unwrap().row(4095), 14_095);
    assert_eq!(tile_remap::bytes(&[]).unwrap().len(), 8);
    for bad in [
        vec![(1, 5)],
        vec![(4096, 5)],
        vec![(3, 0x0100_0000)],
        vec![(3, 5), (3, 6)],
    ] {
        assert!(tile_remap::bytes(&bad).is_err(), "{bad:?}");
    }
    let too_many: Vec<(u16, u32)> = (0..4097).map(|i| (i as u16, 0)).collect();
    assert!(tile_remap::bytes(&too_many).is_err());
}

#[test]
fn registrations_write_and_parse_back() {
    let mut layer = layer();
    layer.insert("art/scenery/mf000001.frm", vec![1]).unwrap();
    layer.insert("art/critters/mfcrit.frm", vec![1]).unwrap();
    layer
        .insert(
            "proto/scenery/00005000.pro",
            0x0200_1388u32.to_be_bytes().to_vec(),
        )
        .unwrap();
    layer.insert("maps/tc_hall.map", vec![0; 4]).unwrap();
    layer
        .insert(
            "maps/tc_hall.tlx",
            tile_remap::bytes(&[(4000, 5000)]).unwrap(),
        )
        .unwrap();

    layer.register_art(2, "MF000001.FRM", 5000).unwrap();
    layer.register_art(1, "mfcrit.frm", 4095).unwrap();
    layer
        .register_proto(Category::Scenery, "00005000.pro", 5000)
        .unwrap();
    layer
        .add_tile_remap("TC_Hall.map", "Maps/tc_hall.tlx")
        .unwrap();

    let text = layer.manifest_text().unwrap();
    assert!(
        text.contains("[[art]]\ncategory = \"scenery\"\nfile = \"mf000001.frm\"\nindex = 5000\n")
    );
    assert!(
        text.contains(
            "[[protos]]\ncategory = \"scenery\"\nfile = \"00005000.pro\"\nindex = 5000\n"
        )
    );
    assert!(text.contains("[[tile_remap]]\nmap = \"tc_hall.map\"\nfile = \"maps/tc_hall.tlx\"\n"));
    let manifest = ModManifest::parse(&text).unwrap();
    assert_eq!(
        manifest.art,
        [
            ArtRegistration {
                category: 2,
                file: "mf000001.frm".into(),
                index: 5000,
                fidgets: [0; 3],
            },
            ArtRegistration {
                category: 1,
                file: "mfcrit.frm".into(),
                index: 4095,
                fidgets: [0; 3],
            }
        ]
    );
    assert_eq!(manifest.protos.len(), 1);
    assert_eq!(
        (manifest.protos[0].category, manifest.protos[0].index),
        (2, 5000)
    );
    let registry = ModRegistry::build([&manifest]).unwrap();
    assert_eq!(
        registry.tile_remap("tc_hall.map").unwrap().file,
        "maps/tc_hall.tlx"
    );

    // The folder writes and its manifest reads back the same rows.
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("layer");
    layer.write(&out).unwrap();
    let written = std::fs::read_to_string(out.join("vault-mod.toml")).unwrap();
    assert_eq!(ModManifest::parse(&written).unwrap().art, manifest.art);
}

#[test]
fn registrations_refuse_what_the_engine_refuses() {
    let mut layer = layer();
    for file in ["mf000001.frm", "a.frm", "b.frm", "w.frm"] {
        layer
            .insert(&format!("art/scenery/{file}"), vec![1])
            .unwrap();
    }
    layer.insert("art/critters/c.frm", vec![1]).unwrap();
    layer.insert("art/heads/h.frm", vec![1]).unwrap();
    layer.insert("art/walls/walls.lst", list(10)).unwrap();
    layer.insert("art/walls/w.frm", vec![1]).unwrap();
    let before = layer.manifest().clone();
    let refused = [
        layer.register_art(2, "mf0000001.frm", 5000).unwrap_err(), // 13 bytes
        layer.register_art(2, "a b.frm", 5000).unwrap_err(),
        layer.register_art(2, "a,b.frm", 5000).unwrap_err(),
        layer.register_art(2, "a;b.frm", 5000).unwrap_err(),
        layer.register_art(2, "a\tb.frm", 5000).unwrap_err(),
        layer.register_art(2, "x/a.frm", 5000).unwrap_err(),
        layer.register_art(2, "absent.frm", 5000).unwrap_err(),
        layer.register_art(1, "c.frm", 4096).unwrap_err(),
        layer.register_art(8, "h.frm", 4096).unwrap_err(),
        layer.register_art(11, "a.frm", 5000).unwrap_err(),
        layer.register_art(2, "a.frm", 0x0100_0000).unwrap_err(),
        // Inside the layer's own walls list of 10 rows.
        layer.register_art(3, "w.frm", 9).unwrap_err(),
    ];
    for error in &refused {
        assert!(matches!(error, EmitError::Manifest(_)), "{error}");
    }
    assert_eq!(layer.manifest(), &before);
    layer.register_art(3, "w.frm", 10).unwrap();
    layer.register_art(2, "mf000001.frm", 5000).unwrap();
    // One (category, index) twice.
    assert!(layer.register_art(2, "a.frm", 5000).is_err());
    layer.register_art(2, "a.frm", 5001).unwrap();

    // Prototypes.
    layer
        .insert("proto/items/00000009.pro", 9u32.to_be_bytes().to_vec())
        .unwrap();
    layer
        .insert(
            "proto/items/items.lst",
            b"00000001.pro\n00000002.pro\n".to_vec(),
        )
        .unwrap();
    assert!(
        layer
            .register_proto(Category::Item, "00000009.pro", 0)
            .is_err()
    );
    assert!(
        layer
            .register_proto(Category::Item, "00000009.pro", 2)
            .is_err()
    );
    assert!(
        layer
            .register_proto(Category::Item, "00000009.pro", 8)
            .is_err()
    ); // stored PID 9
    assert!(
        layer
            .register_proto(Category::Item, "missing.pro", 9)
            .is_err()
    );
    assert!(layer.register_proto(Category::Item, "a b.pro", 9).is_err());
    assert!(
        layer
            .register_proto(Category::Critter, "00000009.pro", 9)
            .is_err()
    );
    layer
        .register_proto(Category::Item, "00000009.pro", 9)
        .unwrap();
    assert!(
        layer
            .register_proto(Category::Item, "00000009.pro", 9)
            .is_err()
    );

    // Tile remaps.
    layer.insert("maps/hall.tlx", vec![0; 3]).unwrap();
    assert!(layer.add_tile_remap("hall.map", "maps/hall.tlx").is_err()); // no map
    layer.insert("maps/hall.map", vec![0; 4]).unwrap();
    assert!(layer.add_tile_remap("hall.map", "maps/hall.tlx").is_err()); // bad sidecar
    assert!(layer.add_tile_remap("hall.map", "maps/none.tlx").is_err());
    assert!(
        layer
            .add_tile_remap("maps/hall.map", "maps/hall.tlx")
            .is_err()
    );
    layer
        .insert("maps/hall.tlx", tile_remap::bytes(&[(5, 4096)]).unwrap())
        .unwrap();
    layer.add_tile_remap("hall.map", "maps/hall.tlx").unwrap();
    assert!(layer.add_tile_remap("HALL.MAP", "maps/hall.tlx").is_err());
}

#[test]
fn write_checks_the_rows_against_the_files_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let mut layer = layer();
    layer.insert("art/scenery/a.frm", vec![1]).unwrap();
    layer.register_art(2, "a.frm", 20).unwrap();
    layer.write(&dir.path().join("ok")).unwrap();
    // A list shipped afterwards that covers the registered row.
    layer.insert("art/scenery/scenery.lst", list(21)).unwrap();
    let error = layer.write(&dir.path().join("art")).unwrap_err();
    assert!(error.to_string().contains("inside the layer's"), "{error}");

    let mut layer = self::layer();
    layer.insert("maps/m.map", vec![0; 4]).unwrap();
    layer
        .insert("maps/m.tlx", tile_remap::bytes(&[(2, 3)]).unwrap())
        .unwrap();
    layer.add_tile_remap("m.map", "maps/m.tlx").unwrap();
    layer.insert("maps/m.tlx", b"VTLX".to_vec()).unwrap();
    assert!(layer.write(&dir.path().join("remap")).is_err());

    let mut layer = self::layer();
    layer
        .insert(
            "proto/walls/00000003.pro",
            0x0300_0003u32.to_be_bytes().to_vec(),
        )
        .unwrap();
    layer
        .register_proto(Category::Wall, "00000003.pro", 3)
        .unwrap();
    layer
        .insert(
            "proto/walls/00000003.pro",
            0x0300_0004u32.to_be_bytes().to_vec(),
        )
        .unwrap();
    assert!(layer.write(&dir.path().join("proto")).is_err());
}

#[test]
fn spill_off_keeps_the_cap_and_every_byte() {
    let base = list(4095);
    let mut plain = ArtList::from_base(2, &base).unwrap();
    let mut off = ArtList::from_base(2, &base)
        .unwrap()
        .with_spill(false)
        .unwrap();
    assert_eq!(plain.push("new.frm").unwrap(), 4095);
    assert_eq!(off.push_row("new.frm").unwrap(), 4095);
    assert!(matches!(
        plain.push("more.frm"),
        Err(EmitError::FidBudget { .. })
    ));
    assert!(matches!(
        off.push_row("more.frm"),
        Err(EmitError::FidBudget { .. })
    ));
    assert!(off.reserve(1).is_err());
    assert_eq!(plain.to_bytes(), off.to_bytes());
    assert_eq!(off.rows(), 4096);
    assert_eq!(off.spilled().count(), 0);
}

#[test]
fn spill_registers_rows_past_the_list_with_extended_identifiers() {
    let base = list(4094);
    let mut scenery = ArtList::from_base(2, &base)
        .unwrap()
        .with_spill(true)
        .unwrap();
    assert!(scenery.spills());
    scenery.reserve(10).unwrap();
    let names = [
        "mf000001.frm",
        "mf000002.frm",
        "mf000003.frm",
        "mf000004.frm",
    ];
    let fids: Vec<Fid> = names.iter().map(|n| scenery.push_fid(n).unwrap()).collect();
    assert_eq!(
        fids,
        [
            Fid(0x0200_0FFE),
            Fid(0x0200_0FFF),
            Fid(0x8200_1000),
            Fid(0x8200_1001)
        ]
    );
    // Found again without case, spilled rows included.
    assert_eq!(scenery.push_row("MF000003.FRM").unwrap(), 4096);
    assert_eq!(scenery.find_row("s0004.frm"), Some(4));
    assert_eq!(scenery.row_fid(4097).unwrap(), Fid(0x8200_1001));
    assert!(scenery.row_fid(4098).is_err());
    // `push` never spills.
    assert!(matches!(
        scenery.push("other.frm"),
        Err(EmitError::FidBudget { .. })
    ));
    // A spilled name must be an `[[art]]` list name.
    assert!(matches!(
        scenery.push_row("toolongname1.frm"),
        Err(EmitError::Art(_))
    ));
    assert_eq!(
        (scenery.len(), scenery.rows(), scenery.remaining()),
        (4096, 4098, 0)
    );
    assert_eq!(
        scenery.spilled().collect::<Vec<_>>(),
        [(4096, "mf000003.frm"), (4097, "mf000004.frm")]
    );
    // The list file holds 4,096 rows, unchanged base bytes first.
    let file = scenery.to_bytes();
    assert!(file.starts_with(&base));
    assert_eq!(
        LstTable::parse(&file, LstKind::Art)
            .unwrap()
            .entries()
            .len(),
        4096
    );
    // ArtList::path resolves extended identifiers as the engine will.
    assert_eq!(scenery.path(fids[3]).unwrap(), "art/scenery/mf000004.frm");

    // Registration needs the files and the list in the layer.
    let mut layer = layer();
    assert!(scenery.register_spilled(&mut layer).is_err());
    for name in names {
        layer
            .insert(&format!("art/scenery/{name}"), vec![1])
            .unwrap();
    }
    layer.insert(&scenery.list_path(), file.clone()).unwrap();
    scenery.register_spilled(&mut layer).unwrap();
    // Again after one more push: only the new row is added.
    assert_eq!(scenery.push_fid("mf000005.frm").unwrap(), Fid(0x8200_1002));
    layer.insert("art/scenery/mf000005.frm", vec![1]).unwrap();
    scenery.register_spilled(&mut layer).unwrap();
    let manifest = ModManifest::parse(&layer.manifest_text().unwrap()).unwrap();
    assert_eq!(
        manifest
            .art
            .iter()
            .map(|a| (a.category, a.file.as_str(), a.index))
            .collect::<Vec<_>>(),
        [
            (2, "mf000003.frm", 4096),
            (2, "mf000004.frm", 4097),
            (2, "mf000005.frm", 4098)
        ]
    );
    // The engine's catalog over the shipped list and these rows.
    let mut catalog = ArtCatalog::default();
    catalog.insert(2, LstTable::parse(&file, LstKind::Art).unwrap());
    catalog.register(&manifest.art).unwrap();
    assert_eq!(catalog.list_len(2), 4099);
    for (fid, name) in [
        (Fid(0x0200_0FFF), "mf000002.frm"),
        (Fid(0x8200_1000), "mf000003.frm"),
        (Fid(0x8200_1002), "mf000005.frm"),
    ] {
        assert_eq!(catalog.path(fid).unwrap(), format!("art/scenery/{name}"));
    }
    let dir = tempfile::tempdir().unwrap();
    layer.write(&dir.path().join("spill")).unwrap();

    // Critters and heads never spill.
    assert!(ArtList::new(1).unwrap().with_spill(true).is_err());
    assert!(ArtList::new(8).unwrap().with_spill(true).is_err());
    // Spill cannot be turned off once rows spilled.
    assert!(scenery.clone().with_spill(false).is_err());
}
