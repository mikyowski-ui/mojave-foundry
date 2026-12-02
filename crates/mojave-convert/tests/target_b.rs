//! Target B's options on the linked, two-storey mini mart
//! (`common::mini_mart::write_linked`): with nothing set, or with the
//! options at today's values, the map stage's key and every output byte are
//! what they were; the backdrop target builds, writes its backdrop and is
//! deterministic.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::mini_mart;
use mojave_convert::target_b::{BackdropSpec, RenderTarget};
use mojave_convert::{Inputs, Install, pipeline};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn files(inputs: &Inputs) -> BTreeMap<String, Vec<u8>> {
    map_builder::read_layer(&inputs.mod_dir())
        .expect("the layer reads back")
        .files()
        .clone()
}

#[test]
fn the_defaults_change_no_key_and_no_byte_and_the_backdrop_builds() {
    let fixture = common::fixture();
    let dir = fixture.root.path().join("linked");
    let mart = mini_mart::write_linked(&dir);
    let inputs_for = |layer_file: &Path, out: &Path| {
        let mut inputs = Inputs::from_args(
            &Install::any(&mart.data_dir, None),
            Some(layer_file.to_str().unwrap()),
            &fixture.f2,
            out,
            2,
        )
        .expect("inputs");
        inputs.standalone = true;
        inputs
    };
    let layer_text = std::fs::read_to_string(&mart.layer_file).unwrap();
    let write_layer = |name: &str, text: String| -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };

    let out: PathBuf = fixture.root.path().join("out-b");
    let mut inputs = inputs_for(&mart.layer_file, &out);
    pipeline::all(&inputs).expect("the pipeline runs");
    let baseline = files(&inputs);
    assert_eq!(inputs.render_target().unwrap(), RenderTarget::Tiles);
    assert!(inputs.backdrop().unwrap().is_none());
    assert!(inputs.districts().unwrap().is_none());

    // Written out at its default, the target is the same key: a warm copy
    // of the run is reused, by flag and by a layer file's top-level key and
    // a map's own.
    let warm_out = fixture.root.path().join("out-b-warm");
    copy_dir(&out, &warm_out);
    let mut warm = inputs_for(&mart.layer_file, &warm_out);
    assert!(mojave_convert::map::map(&warm).unwrap().reused);
    warm.render_target_cli = Some(RenderTarget::Tiles);
    assert!(mojave_convert::map::map(&warm).unwrap().reused);
    let top = write_layer(
        "tiles-top.layer.toml",
        format!("render_target = \"tiles\"\n{layer_text}"),
    );
    assert!(
        mojave_convert::map::map(&inputs_for(&top, &warm_out))
            .unwrap()
            .reused
    );
    let entry = write_layer(
        "tiles-entry.layer.toml",
        layer_text.replace(
            "map = \"mmstore\"",
            "map = \"mmstore\"\nrender_target = \"tiles\"",
        ),
    );
    assert_ne!(entry, mart.layer_file);
    assert!(
        mojave_convert::map::map(&inputs_for(&entry, &warm_out))
            .unwrap()
            .reused
    );

    // Built afresh with the target written out, byte for byte the same.
    let zero_out = fixture.root.path().join("out-b-zero");
    copy_dir(&out, &zero_out);
    std::fs::remove_file(zero_out.join("cache").join("map.key")).unwrap();
    let mut zero = inputs_for(&top, &zero_out);
    zero.render_target_cli = Some(RenderTarget::Tiles);
    assert!(!mojave_convert::map::map(&zero).unwrap().reused);
    assert_eq!(files(&zero), baseline);

    // The backdrop target on one map of the layer builds: that map's
    // backdrop is written (index and chunks), the other map keeps its
    // tiles and no backdrop, and a second build from the same inputs gives
    // the same bytes.
    let file = write_layer(
        "backdrop-store.layer.toml",
        layer_text.replace(
            "map = \"mmstore\"",
            "map = \"mmstore\"\nrender_target = \"backdrop\"",
        ),
    );
    let painted_out = fixture.root.path().join("out-b-painted");
    copy_dir(&out, &painted_out);
    let painted_inputs = inputs_for(&file, &painted_out);
    assert!(!mojave_convert::map::map(&painted_inputs).unwrap().reused);
    let painted = files(&painted_inputs);
    assert!(
        painted.contains_key("maps/mmstore.bkd"),
        "{:?}",
        painted.keys()
    );
    assert!(
        painted
            .keys()
            .any(|k| k.starts_with("maps/mmstore/e0/") && k.ends_with(".bkc"))
    );
    assert!(!painted.keys().any(|k| k.starts_with("maps/mmlot.bkd")));
    let report = std::fs::read_to_string(painted_out.join("map-report.md")).unwrap();
    assert!(report.contains("## Target B"), "{report}");
    assert!(report.contains("### Backdrop `mmstore`"), "{report}");
    let again_out = fixture.root.path().join("out-b-painted-again");
    copy_dir(&out, &again_out);
    std::fs::remove_file(again_out.join("cache").join("map.key")).unwrap();
    let again = inputs_for(&file, &again_out);
    assert!(!mojave_convert::map::map(&again).unwrap().reused);
    assert_eq!(files(&again), painted);
    // The painted layer is cached under its own key: built once more it is
    // reused, and the tile target's warm copy is untouched.
    assert!(mojave_convert::map::map(&painted_inputs).unwrap().reused);
    assert!(mojave_convert::map::map(&warm).unwrap().reused);
    // By flag over the whole layer, too.
    let flag_out = fixture.root.path().join("out-b-flag");
    copy_dir(&out, &flag_out);
    let mut flag = inputs_for(&mart.layer_file, &flag_out);
    flag.render_target_cli = Some(RenderTarget::Backdrop);
    mojave_convert::map::map(&flag).expect("the whole layer painted");
    let flagged = files(&flag);
    assert!(flagged.contains_key("maps/mmstore.bkd"));
    assert!(flagged.contains_key("maps/mmlot.bkd"));
    warm.render_target_cli = None;

    // A `[backdrop]` table with the tile target is an error naming the fix,
    // from the file and from `--backdrop`.
    let table = write_layer(
        "table.layer.toml",
        format!("{layer_text}\n[maps.backdrop]\nchunk_size = 128\n"),
    );
    let error = mojave_convert::map::map(&inputs_for(&table, &warm_out))
        .unwrap_err()
        .to_string();
    assert!(error.contains("render_target = \"backdrop\""), "{error}");
    inputs.backdrop_cli = BackdropSpec::parse_assignment("fade=false").unwrap();
    let error = mojave_convert::map::map(&inputs).unwrap_err().to_string();
    assert!(error.contains("--render-target backdrop"), "{error}");
}

/// The layer files `scripts/target-b.sh` builds. The three of the third
/// pass carry no Target B setting of their own: the backdrop profile's
/// defaults (contracts 12.5), and they differ only in names, cells and the
/// world's turn. The split Megaton layer keeps its own settings.
#[test]
fn the_target_b_layer_files_carry_the_comparison_settings() {
    use mojave_convert::layer::LayerSpec;
    use mojave_convert::readability::Readability;
    use mojave_convert::target_b::{Backdrop, Cuts, Districts};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../slices/fo3");
    let load = |name: &str| LayerSpec::load(&dir.join(name)).unwrap_or_else(|e| panic!("{e}"));
    let profile = [
        ("megaton-b.layer.toml", 4, 90.0),
        ("super-duper-mart-b.layer.toml", 2, 0.0),
        ("rivet-city-b.layer.toml", 4, 90.0),
    ];
    for (file, maps, yaw) in profile {
        let layer = load(file);
        assert_eq!(layer.maps.len(), maps, "{file}");
        for map in &layer.maps {
            let slice = &map.slice;
            assert_eq!(slice.render_target, Some(RenderTarget::Backdrop), "{file}");
            assert!(slice.backdrop.is_none() && slice.routes.is_none(), "{file}");
            assert!(slice.entrance.is_none(), "{file}: the default entrance");
            let dials = Readability::from_spec(slice.readability.as_ref().unwrap()).unwrap();
            assert_eq!(dials.world_yaw_deg, yaw, "{file}");
            assert!(dials.fit_view_border, "{file}");
            let spec = slice.readability.as_ref().unwrap();
            if slice.is_interior() {
                // The profile's interior keys.
                assert_eq!(spec.units_per_hex, Some(56.0), "{file}");
                assert_eq!(slice.footprints, Some(true), "{file}");
                assert_eq!(
                    slice.navmesh_coverage.as_deref(),
                    Some("share:0.5"),
                    "{file}"
                );
                assert_eq!(
                    Backdrop::from_spec_for(&BackdropSpec::default(), true).unwrap(),
                    Backdrop::interior()
                );
            } else {
                // An exterior is fitted to its focus area in the map stage.
                assert_eq!(spec.units_per_hex, None, "{file}");
                assert_eq!(slice.levels.as_deref(), Some("auto"), "{file}");
            }
            assert!(slice.districts.is_none(), "{file}");
        }
    }
    // The files differ only in names, cells and the turn (and Megaton's
    // optional [sim_options]).
    let shape = |name: &str| -> Vec<String> {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        let mut out = Vec::new();
        for line in text.lines() {
            if line.starts_with('#') || line.starts_with("[sim_options]") {
                if line.starts_with("[sim_options]") {
                    break;
                }
                continue;
            }
            let key = line.split('=').next().unwrap_or("").trim();
            if ["slice", "interior"].contains(&key) {
                out.push("source = ...".to_owned());
            } else if ["name", "start", "map", "world_yaw_deg"].contains(&key) {
                out.push(format!("{key} = ..."));
            } else {
                out.push(line.to_owned());
            }
        }
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        out
    };
    let megaton = shape("megaton-b.layer.toml");
    assert_eq!(megaton, shape("rivet-city-b.layer.toml"));
    // The Mart has two maps where the others have four: the same lines,
    // two map entries fewer.
    let mart = shape("super-duper-mart-b.layer.toml");
    assert_eq!(megaton[..mart.len()], mart[..]);

    // The two town-map hubs: the same shape as the Target B layers plus
    // `hub = true`, and the same as each other but for names, maps and the
    // turn: each lists its own interiors (how many is the town's), so the
    // map entries are compared apart from the rest.
    let mut hub = megaton.clone();
    hub.insert(
        hub.iter().position(|l| l == "sim = true").expect("sim") + 1,
        "hub = true".to_owned(),
    );
    let without_maps = |lines: &[String]| -> Vec<String> {
        lines
            .iter()
            .filter(|l| !["[[maps]]", "source = ...", "map = ..."].contains(&l.as_str()))
            .filter(|l| !l.trim().is_empty())
            .cloned()
            .collect()
    };
    let map_entries = |lines: &[String]| -> Vec<String> {
        lines
            .iter()
            .filter(|l| ["[[maps]]", "source = ...", "map = ..."].contains(&l.as_str()))
            .cloned()
            .collect()
    };
    let megaton_hub = shape("megaton-hub.layer.toml");
    let rivet_hub = shape("rivet-city-hub.layer.toml");
    assert_eq!(without_maps(&megaton_hub), without_maps(&hub));
    assert_eq!(without_maps(&rivet_hub), without_maps(&megaton_hub));
    for entries in [map_entries(&megaton_hub), map_entries(&rivet_hub)] {
        assert!(entries.len() >= 6 && entries.len() % 3 == 0, "{entries:?}");
        assert!(
            entries
                .chunks(3)
                .all(|c| c == ["[[maps]]", "source = ...", "map = ..."]),
            "{entries:?}"
        );
    }
    for file in ["megaton-hub.layer.toml", "rivet-city-hub.layer.toml"] {
        let layer = load(file);
        assert!(layer.hub, "{file}");
        assert!(
            layer.presence_copies,
            "{file}: vanish at the exit needs copies"
        );
    }

    // The split layer keeps its own settings and its districts.
    let split = load("megaton-b-split.layer.toml");
    let first = &split.maps[0].slice;
    let districts = Districts::from_slice(first).unwrap().expect("districts");
    assert_eq!(districts.cuts, Cuts::Polygons);
    let stems: Vec<&str> = districts.districts.iter().map(|d| d.map.as_str()).collect();
    assert_eq!(stems, ["megaton", "megaton2"]);
    let dials = Readability::from_spec(first.readability.as_ref().unwrap()).unwrap();
    assert_eq!((dials.units_per_hex, dials.world_yaw_deg), (56.0, 90.0));
}
