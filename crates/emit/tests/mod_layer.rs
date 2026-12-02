//! The mod layer: written through `write_mod_folder`, read back, mounted
//! over an in-memory base through `LayeredVfs`, and re-run safely.

use emit::{EmitError, ModLayer};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use vault_formats::mod_manifest::{MANIFEST, ModManifest, ModRegistry, README};
use vault_formats::vfs::{ByteSource, LocalDirProvider, MemoryDir, MemoryMount};
use vault_formats::{GameProfile, LayeredVfs, Vfs};

fn layer(id: &str, art: &[u8]) -> ModLayer {
    let mut layer = ModLayer::new(id, "Synthetic test layer", "0.1.0").unwrap();
    layer
        .insert("art/scenery/scenery.lst", art.to_vec())
        .unwrap();
    layer
        .insert("ART\\Scenery\\Rock01.FRM", vec![1, 2, 3])
        .unwrap();
    layer.insert("maps/testmap.map", vec![0; 8]).unwrap();
    layer
        .insert("maps/testmap.gam", b"MAP_GLOBAL_VARS:\n".to_vec())
        .unwrap();
    layer.register_map("TESTMAP.MAP", 200).unwrap();
    layer
}

/// Every file under `dir`, by relative path with `/` separators.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                let key = relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.insert(key, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

#[test]
fn a_written_layer_reads_back_and_mounts_over_a_base() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("mods").join("synthetic");
    let layer = layer("synthetic-test", b"rock01.frm\n");
    layer.write(&dir).unwrap();

    let files = tree(&dir);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            README,
            "art/scenery/rock01.frm",
            "art/scenery/scenery.lst",
            "maps/testmap.gam",
            "maps/testmap.map",
            MANIFEST,
        ]
    );
    let manifest = ModManifest::parse(std::str::from_utf8(&files[MANIFEST]).unwrap()).unwrap();
    assert_eq!(&manifest, layer.manifest());
    assert_eq!(manifest.id.as_deref(), Some("synthetic-test"));
    assert_eq!(manifest.maps.len(), 1);
    assert_eq!(
        (manifest.maps[0].file.as_str(), manifest.maps[0].number),
        ("testmap.map", 200)
    );

    // Base data: a corpus with its own art list and one other file.
    let base_tree = MemoryDir::new([
        (
            "art/scenery/scenery.lst",
            ByteSource::new(b"base.frm\n".to_vec()).unwrap(),
        ),
        ("color.pal", ByteSource::new(vec![0; 4]).unwrap()),
    ])
    .unwrap();
    let base = MemoryMount {
        profile: GameProfile::Fallout2,
        loose: Some(base_tree),
        ..MemoryMount::default()
    }
    .mount()
    .unwrap();
    let mounted = vault_formats::vfs::ModLayer::new(
        "mods/synthetic",
        Some(LocalDirProvider::mount(&dir).unwrap()),
        None,
        None,
    );
    let vfs = LayeredVfs::new(Arc::new(base), vec![mounted]);
    let (bytes, served) = vfs
        .read_with_layer("art/scenery/rock01.frm", 1 << 20)
        .unwrap();
    assert_eq!(
        (bytes, served.as_deref()),
        (vec![1, 2, 3], Some("mods/synthetic"))
    );
    // The layer's list replaces the base list whole.
    assert_eq!(
        vfs.read("art/scenery/scenery.lst").unwrap(),
        b"rock01.frm\n"
    );
    let (_, served) = vfs.read_with_layer("color.pal", 64).unwrap();
    assert_eq!(served, None);
    let registry = ModRegistry::from_vfs(&vfs).unwrap();
    assert_eq!(registry.map_number(b"testmap.map"), Some(200));
    assert_eq!(registry.map_number(b"TESTMAP.SAV"), Some(200));
}

#[test]
fn output_is_byte_identical_across_runs() {
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    layer("same", b"x.frm\n").write(&a).unwrap();
    layer("same", b"x.frm\n").write(&b).unwrap();
    assert_eq!(tree(&a), tree(&b));
}

#[test]
fn a_rerun_replaces_its_own_output() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("out");
    let mut first = layer("rerun", b"one.frm\n");
    first.insert("data/stale.txt", b"old".to_vec()).unwrap();
    first.write(&dir).unwrap();
    assert!(dir.join("data/stale.txt").exists());
    let second = layer("rerun", b"two.frm\n");
    second.write(&dir).unwrap();
    assert!(!dir.join("data").exists(), "files of the old run are gone");
    assert_eq!(
        std::fs::read(dir.join("art/scenery/scenery.lst")).unwrap(),
        b"two.frm\n"
    );
    // An empty directory is fine too.
    let empty = temp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    second.write(&empty).unwrap();
    assert_eq!(tree(&empty), tree(&dir));
}

#[test]
fn a_foreign_directory_is_refused_and_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let plain = temp.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(plain.join("notes.txt"), b"keep me").unwrap();
    let layer = layer("mine", b"a.frm\n");
    assert!(matches!(
        layer.write(&plain),
        Err(EmitError::ForeignOutput { .. })
    ));
    assert_eq!(std::fs::read(plain.join("notes.txt")).unwrap(), b"keep me");
    assert_eq!(tree(&plain).len(), 1);

    let other = temp.path().join("other");
    ModLayer::new("someone-else", "Another layer", "1")
        .unwrap()
        .write(&other)
        .unwrap();
    let before = tree(&other);
    assert!(matches!(
        layer.write(&other),
        Err(EmitError::ForeignOutput { .. })
    ));
    assert_eq!(tree(&other), before);

    let broken = temp.path().join("broken");
    std::fs::create_dir(&broken).unwrap();
    std::fs::write(broken.join(MANIFEST), b"not = [valid").unwrap();
    assert!(matches!(
        layer.write(&broken),
        Err(EmitError::ForeignOutput { .. })
    ));

    let file = temp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(matches!(
        layer.write(&file),
        Err(EmitError::ForeignOutput { .. })
    ));
}

#[test]
fn invalid_layers_are_refused_before_writing() {
    assert!(ModLayer::new("Bad Id", "name", "1").is_err());
    assert!(ModLayer::new("ok", " ", "1").is_err());
    assert!(
        ModLayer::from_manifest(ModManifest {
            name: "no id".into(),
            ..ModManifest::default()
        })
        .is_err()
    );
    let mut layer = ModLayer::new("ok", "name", "1").unwrap();
    assert!(layer.insert("../escape.txt", vec![]).is_err());
    assert!(layer.insert("vault-mod.toml", vec![]).is_err());
    assert!(layer.insert("README.TXT", vec![]).is_err());
    layer.insert("data/a", vec![]).unwrap();
    assert!(layer.insert("data/a/b", vec![]).is_err());
    assert!(layer.register_map("low.map", 65).is_err());
    assert!(layer.register_map("high.map", 0x1_0000).is_err());
    assert!(layer.register_map("dir/x.map", 100).is_err());
    layer.register_map("absent.map", 100).unwrap();
    assert!(layer.register_map("absent.map", 101).is_err());
    assert!(layer.register_map("other.map", 100).is_err());
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("out");
    assert!(matches!(layer.write(&dir), Err(EmitError::Manifest(_))));
    assert!(!dir.exists());
}

#[test]
fn a_hub_layer_carries_the_cursor_x_ray_and_no_follow_and_others_nothing() {
    let plain = layer("plain", b"rock01.frm\n");
    let text = plain.manifest_text().unwrap();
    assert!(!text.contains("[enhanced]"), "{text}");
    let mut hub = layer("hub", b"rock01.frm\n");
    hub.set_hub(49, [1400, 1500]);
    let text = hub.manifest_text().unwrap();
    let back = ModManifest::parse(&text).unwrap();
    let enhanced = back.enhanced.expect("an [enhanced] table");
    assert_eq!(enhanced.roof_peek.as_deref(), Some(emit::HUB_ROOF_PEEK));
    assert_eq!(
        enhanced.camera_follow.as_deref(),
        Some(emit::HUB_CAMERA_FOLLOW)
    );
    assert_eq!(enhanced.preset, None, "the player's preset is left alone");
}

/// A layer of two script rows (`[[scripts]]`, SPEC-024a §2.1), each with
/// its dialogue file, and no `scripts.lst`.
fn script_layer(id: &str, rows: &[(&str, u32, &str)]) -> ModLayer {
    let mut layer = ModLayer::new(id, "Synthetic script layer", "0.1.0").unwrap();
    for (stem, index, line) in rows {
        layer
            .insert(&format!("scripts/{stem}.int"), vec![0; 42])
            .unwrap();
        layer
            .insert(
                &format!("text/english/dialog/{stem}.msg"),
                format!("{{100}}{{}}{{{line}}}\n").into_bytes(),
            )
            .unwrap();
        layer
            .register_script(&format!("{stem}.int"), *index, 7)
            .unwrap();
    }
    layer
}

/// The engine's rule for message list `list` (SPEC-006 §3.9, the manifest
/// dialogue brief): script row `list - 1` from `scripts.lst` first, the
/// registered row second; its file without `.int` names
/// `text/english/dialog/<stem>.msg`, read through the layered VFS.
fn dialogue_line(vfs: &LayeredVfs, registry: &ModRegistry, list: u32, id: i32) -> Option<String> {
    use vault_formats::{LstKind, LstTable, MsgCatalog};
    let index = list - 1;
    let base = LstTable::parse(&vfs.read("scripts/scripts.lst").ok()?, LstKind::Script).ok()?;
    let file = base
        .script_id(index)
        .and_then(|e| e.name.clone())
        .or_else(|| {
            registry
                .scripts
                .get(&index)
                .map(|r| r.file.clone().into_bytes())
        })?;
    let stem = std::str::from_utf8(&file)
        .ok()?
        .strip_suffix(".int")?
        .to_owned();
    let bytes = vfs.read(&format!("text/english/dialog/{stem}.msg")).ok()?;
    let catalog = MsgCatalog::parse_strict(&bytes).ok()?;
    catalog
        .entries()
        .iter()
        .find(|(k, _)| **k == id)
        .map(|(_, m)| String::from_utf8_lossy(&m.text).into_owned())
}

#[test]
fn script_rows_register_programs_and_their_dialogue_without_a_script_list() {
    let temp = tempfile::tempdir().unwrap();
    let alpha_dir = temp.path().join("mods").join("alpha");
    let beta_dir = temp.path().join("mods").join("beta");
    script_layer(
        "alpha",
        &[
            ("synth_a", 4096, "Line one."),
            ("synth_b", 4097, "Line two."),
        ],
    )
    .write(&alpha_dir)
    .unwrap();
    script_layer("beta", &[("synth_c", 8192, "Other one.")])
        .write(&beta_dir)
        .unwrap();
    let files = tree(&alpha_dir);
    assert!(!files.contains_key("scripts/scripts.lst"));
    let manifest = ModManifest::parse(std::str::from_utf8(&files[MANIFEST]).unwrap()).unwrap();
    let rows: Vec<(&str, u32, u32)> = manifest
        .scripts
        .iter()
        .map(|s| (s.file.as_str(), s.index, s.local_vars))
        .collect();
    assert_eq!(rows, [("synth_a.int", 4096, 7), ("synth_b.int", 4097, 7)]);

    // A base of three rows; both layers mounted, in either order.
    let base_tree = MemoryDir::new([(
        "scripts/scripts.lst",
        ByteSource::new(b"base0.int\nbase1.int\nbase2.int\n".to_vec()).unwrap(),
    )])
    .unwrap();
    for order in [[&alpha_dir, &beta_dir], [&beta_dir, &alpha_dir]] {
        let base = MemoryMount {
            profile: GameProfile::Fallout2,
            loose: Some(base_tree.clone()),
            ..MemoryMount::default()
        }
        .mount()
        .unwrap();
        let layers = order
            .iter()
            .map(|dir| {
                vault_formats::vfs::ModLayer::new(
                    dir.to_string_lossy().into_owned(),
                    Some(LocalDirProvider::mount(dir).unwrap()),
                    None,
                    None,
                )
            })
            .collect();
        let vfs = LayeredVfs::new(Arc::new(base), layers);
        let registry = ModRegistry::from_vfs(&vfs).unwrap();
        assert_eq!(registry.scripts.len(), 3);
        assert_eq!(registry.scripts[&4097].local_vars, 7);
        assert_eq!(
            dialogue_line(&vfs, &registry, 4097, 100).as_deref(),
            Some("Line one.")
        );
        assert_eq!(
            dialogue_line(&vfs, &registry, 4098, 100).as_deref(),
            Some("Line two.")
        );
        assert_eq!(
            dialogue_line(&vfs, &registry, 8193, 100).as_deref(),
            Some("Other one.")
        );
        assert_eq!(
            dialogue_line(&vfs, &registry, 4097, 101),
            None,
            "an absent id"
        );
    }

    // One index in two layers: the engine's registry refuses it.
    let clash_dir = temp.path().join("mods").join("clash");
    script_layer("clash", &[("synth_d", 4096, "Clash.")])
        .write(&clash_dir)
        .unwrap();
    let a = ModManifest::parse(std::str::from_utf8(&tree(&alpha_dir)[MANIFEST]).unwrap()).unwrap();
    let c = ModManifest::parse(std::str::from_utf8(&tree(&clash_dir)[MANIFEST]).unwrap()).unwrap();
    assert!(ModRegistry::build([&a, &c]).is_err());

    // A row the layer's own list holds is refused before writing.
    let mut listed = script_layer("listed", &[("synth_e", 2, "Listed.")]);
    listed
        .insert("scripts/scripts.lst", b"x0.int\nx1.int\nx2.int\n".to_vec())
        .unwrap();
    assert!(matches!(
        listed.write(&temp.path().join("mods").join("listed")),
        Err(EmitError::Manifest(_))
    ));
}
