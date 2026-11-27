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

/// The layer files `scripts/target-b.sh` builds: Target B over the existing
/// slice files, with the settings the comparison names.
#[test]
fn the_target_b_layer_files_carry_the_comparison_settings() {
    use mojave_convert::layer::LayerSpec;
    use mojave_convert::readability::Readability;
    use mojave_convert::target_b::{Backdrop, Cuts, Districts, Routes};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../slices/fo3");
    let load = |name: &str| LayerSpec::load(&dir.join(name)).unwrap_or_else(|e| panic!("{e}"));
    // (file, maps, units per hex, yaw, districts of the first map)
    let cases: [(&str, usize, f64, f64, &[&str]); 3] = [
        ("megaton-b.layer.toml", 4, 67.0, 90.0, &[]),
        (
            "megaton-b-split.layer.toml",
            4,
            56.0,
            90.0,
            &["megaton", "megaton2"],
        ),
        ("super-duper-mart-b.layer.toml", 2, 56.0, 0.0, &[]),
    ];
    for (file, maps, units, yaw, districts) in cases {
        let layer = load(file);
        assert_eq!(layer.maps.len(), maps, "{file}");
        for map in &layer.maps {
            let slice = &map.slice;
            assert_eq!(slice.render_target, Some(RenderTarget::Backdrop), "{file}");
            let backdrop = Backdrop::from_spec(slice.backdrop.as_ref().expect("a table")).unwrap();
            assert!(
                backdrop.fade && backdrop.ceiling_cut_z == Some(180.0),
                "{file}"
            );
            assert_eq!(backdrop.lower_level_dim, 0.55, "{file}");
            assert!(backdrop.ambient_lift > 0.0, "{file}");
            // Coherent routes: Megaton's single map only; every other key
            // of [routes] stays at its default.
            let routes =
                Routes::from_spec(&slice.routes.clone().unwrap_or_default()).expect("routes");
            assert_eq!(
                routes.coherent_routes,
                file == "megaton-b.layer.toml",
                "{file}"
            );
            assert_eq!(
                Routes {
                    coherent_routes: false,
                    ..routes
                },
                Routes::default(),
                "{file}"
            );
            let dials = Readability::from_spec(slice.readability.as_ref().unwrap()).unwrap();
            // The Mart's car park keeps today's window (70 units per hex,
            // not moved for the view border: its references all placed);
            // the store is spread as the layer says.
            let units = if slice.map_stem() == "sdmart" {
                70.0
            } else {
                units
            };
            assert_eq!(
                (dials.units_per_hex, dials.world_yaw_deg),
                (units, yaw),
                "{file}"
            );
            if slice.map_stem() == "sdmart" {
                assert!(!dials.fit_view_border, "{file}");
            }
        }
        let split = Districts::from_slice(&layer.maps[0].slice).unwrap();
        match (districts.is_empty(), split) {
            (true, None) => {}
            (false, Some(split)) => {
                assert_eq!(split.cuts, Cuts::Polygons, "{file}");
                let stems: Vec<&str> = split.districts.iter().map(|d| d.map.as_str()).collect();
                assert_eq!(stems, districts, "{file}");
            }
            (_, other) => panic!("{file}: districts {other:?}"),
        }
        for map in &layer.maps[1..] {
            assert!(map.slice.districts.is_none(), "{file}");
        }
    }
    // Target A's layers carry none of it.
    for file in ["megaton.layer.toml", "super-duper-mart.layer.toml"] {
        for map in &load(file).maps {
            assert!(map.slice.render_target.is_none() && map.slice.backdrop.is_none());
            assert!(map.slice.readability.is_none(), "{file}");
        }
    }
}
