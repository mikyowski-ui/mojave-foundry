//! `--logic-only` builds (contracts 13) on the synthetic linked mini mart
//! with the Pass 2 records (`common::mini_mart::write_sim`: two maps, a
//! linked door, a locked door with its key, a terminal, a trigger volume, a
//! scripted clerk): the logic-only layer holds every placed object, link,
//! trigger and script row of a rendered build, is byte-identical across
//! runs and `--jobs`, is marked as such, and building it leaves a rendered
//! build of the same directory exactly as it was.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use common::mini_mart::{self, key};
use mojave_convert::{Inputs, Install, logic_only, pipeline, placements};

fn tree_of(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    common::tree(dir).into_iter().collect()
}

fn inputs(fixture: &common::Fixture, layer: &Path, out: &str, jobs: usize, logic: bool) -> Inputs {
    let data = fixture.root.path().join("sim").join("Data");
    let mut inputs = Inputs::from_args(
        &Install::any(&data, None),
        Some(layer.to_str().expect("utf-8")),
        &fixture.f2,
        &fixture.root.path().join(out),
        jobs,
    )
    .expect("inputs");
    inputs.standalone = true;
    inputs.logic_only = logic;
    inputs
}

/// What a build's logic is: (map, reference, kind, elevation) of every
/// placed object, the triggers, and the layer's script, reader and map rows.
type Logic = (
    BTreeSet<(String, String, String, u8)>,
    BTreeSet<(String, String)>,
    Vec<String>,
);

fn logic_of(out: &Path) -> Logic {
    let index = placements::read(out).expect("reads").expect("the index");
    let placed = index
        .placed
        .iter()
        .map(|p| {
            (
                p.map.clone(),
                p.reference.clone().unwrap_or_default(),
                format!("{:?}", p.kind),
                p.elevation,
            )
        })
        .collect();
    let triggers = index
        .triggers
        .iter()
        .map(|t| (t.map.clone(), t.reference.clone()))
        .collect();
    let manifest =
        std::fs::read_to_string(out.join("mods/mojave/vault-mod.toml")).expect("manifest");
    let rows = manifest
        .lines()
        .filter(|l| l.starts_with("[[") || l.starts_with("index =") || l.starts_with("id ="))
        .map(str::to_owned)
        .collect();
    (placed, triggers, rows)
}

#[test]
fn a_logic_only_build_keeps_the_logic_is_deterministic_and_is_marked() {
    let fixture = common::fixture();
    let mart = mini_mart::write_sim(&fixture.root.path().join("sim"));
    let rendered = inputs(&fixture, &mart.layer_file, "out-rendered", 2, false);
    pipeline::all(&rendered).expect("the rendered build");
    let a = inputs(&fixture, &mart.layer_file, "out-logic-a", 1, true);
    let summary = pipeline::all(&a).expect("the logic-only build");
    assert!(summary.sim.is_some(), "the layer's simulation stage ran");
    let b = inputs(&fixture, &mart.layer_file, "out-logic-b", 3, true);
    pipeline::all(&b).expect("the second logic-only build");

    // Byte-identical across runs and --jobs.
    assert_eq!(tree_of(&a.mod_dir()), tree_of(&b.mod_dir()));
    for file in ["map-placements.json", "map-sim.json", "logic-only.txt"] {
        assert_eq!(
            std::fs::read(a.out.join(file)).expect(file),
            std::fs::read(b.out.join(file)).expect(file),
            "{file}"
        );
    }

    // The rendered build's objects, triggers and rows, all there.
    let (r_placed, r_triggers, r_rows) = logic_of(&rendered.out);
    let (l_placed, l_triggers, l_rows) = logic_of(&a.out);
    let missing: Vec<_> = r_placed.difference(&l_placed).collect();
    assert!(
        missing.is_empty(),
        "objects the logic-only build lacks: {missing:?}"
    );
    assert_eq!(r_triggers, l_triggers);
    assert!(!l_triggers.is_empty(), "the trigger volume is indexed");
    for wanted in [
        mini_mart::R_TERMINAL,
        mini_mart::R_LINKED_DOOR,
        mini_mart::R_TRIGGER,
        mini_mart::R_CLERK,
    ] {
        let k = key(wanted);
        assert!(
            l_placed.iter().any(|p| p.1 == k) || l_triggers.iter().any(|t| t.1 == k),
            "{k} is in the logic-only build"
        );
    }
    let scripts = |rows: &[String]| rows.iter().filter(|l| *l == "[[scripts]]").count();
    assert!(scripts(&l_rows) > 0, "the simulation stage's script rows");
    assert_eq!(scripts(&r_rows), scripts(&l_rows));
    let count = |rows: &[String], what: &str| rows.iter().filter(|l| *l == what).count();
    assert_eq!(count(&r_rows, "[[readers]]"), count(&l_rows, "[[readers]]"));
    assert_eq!(count(&r_rows, "[[maps]]"), count(&l_rows, "[[maps]]"));

    // The same hexes for what stands where its reference stands.
    let hexes = |out: &Path| -> BTreeMap<String, (u8, i32)> {
        placements::read(out)
            .expect("reads")
            .expect("index")
            .placed
            .iter()
            .filter(|p| {
                matches!(
                    p.kind,
                    placements::PlacedKind::Door
                        | placements::PlacedKind::Terminal
                        | placements::PlacedKind::Container
                )
            })
            .map(|p| {
                (
                    p.reference.clone().unwrap_or_default(),
                    (p.elevation, p.hex),
                )
            })
            .collect()
    };
    let (rh, lh) = (hexes(&rendered.out), hexes(&a.out));
    assert!(!rh.is_empty());
    for (reference, at) in &rh {
        assert_eq!(lh.get(reference), Some(at), "{reference}");
    }

    // Marked, keyed apart, numbered apart.
    assert!(logic_only::is_logic_only(&a.out));
    assert!(!logic_only::is_logic_only(&rendered.out));
    let manifest = |out: &Path| {
        std::fs::read_to_string(out.join("mods/mojave/vault-mod.toml")).expect("manifest")
    };
    assert!(manifest(&a.out).contains(logic_only::NAME_SUFFIX));
    assert!(!manifest(&rendered.out).contains(logic_only::NAME_SUFFIX));
    let key_text = std::fs::read_to_string(a.out.join("cache/map.key")).expect("key");
    assert!(key_text.starts_with(logic_only::KEY_TAG));
    let ids = |out: &Path| -> Vec<u32> {
        placements::read(out)
            .expect("reads")
            .expect("index")
            .placed
            .iter()
            .filter_map(|p| p.object_id)
            .collect()
    };
    assert!(
        ids(&a.out)
            .iter()
            .all(|id| *id >= logic_only::OBJECT_ID_BASE)
    );
    assert!(
        ids(&rendered.out)
            .iter()
            .all(|id| *id < logic_only::OBJECT_ID_BASE)
    );
    // No picture: the logic-only layer is a fraction of the rendered one.
    let size = |dir: &Path| tree_of(dir).values().map(Vec::len).sum::<usize>();
    assert!(size(&a.mod_dir()) < size(&rendered.mod_dir()));
    assert!(
        a.out
            .join(logic_only::CRITTERS_DIR)
            .join("index.json")
            .is_file()
    );
}

#[test]
fn a_rendered_build_is_unchanged_by_a_logic_only_build_of_its_directory() {
    let fixture = common::fixture();
    let mart = mini_mart::write_sim(&fixture.root.path().join("sim"));
    let rendered = inputs(&fixture, &mart.layer_file, "out", 2, false);
    pipeline::all(&rendered).expect("the rendered build");
    let first = tree_of(&rendered.mod_dir());
    let first_index = std::fs::read(rendered.out.join("map-placements.json")).expect("index");
    // The flag on, in the same directory: its own key, its own output.
    let logic = inputs(&fixture, &mart.layer_file, "out", 2, true);
    pipeline::all(&logic).expect("the logic-only build");
    assert!(logic_only::is_logic_only(&rendered.out));
    assert_ne!(tree_of(&rendered.mod_dir()), first);
    // The flag off again: every byte of the first rendered build, the mark
    // gone.
    pipeline::all(&rendered).expect("the rendered build again");
    assert_eq!(tree_of(&rendered.mod_dir()), first);
    assert_eq!(
        std::fs::read(rendered.out.join("map-placements.json")).expect("index"),
        first_index
    );
    assert!(!logic_only::is_logic_only(&rendered.out));
}
