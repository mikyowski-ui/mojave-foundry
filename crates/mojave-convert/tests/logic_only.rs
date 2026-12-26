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
use std::sync::Arc;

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

/// A creature's prototype has the figures of the record that supplies its
/// statistics (contracts 14.58): with the catalogue's packet, team and
/// goods, and without a catalogue as the record has them.
#[test]
fn a_creature_has_its_own_figures_in_a_logic_only_build() {
    use emit::items::Skill;
    use vault_formats::pro::PrototypeData;

    let fixture = common::fixture();
    let sim = fixture.root.path().join("sim");
    let mart = mini_mart::write_sim(&sim);
    // (catalogue, health 60 at level 4, experience, blow 15): by the table, or
    // as `creature_fighter` has them.
    for (loot, hit_points, experience, blow) in [(true, 34, 65, 9), (false, 60, 40, 15)] {
        if !loot {
            for slice in ["lot.toml", "store.toml"] {
                let text = std::fs::read_to_string(sim.join(slice)).expect(slice);
                assert!(text.contains("loot = true"), "{slice}");
                std::fs::write(sim.join(slice), text.replace("loot = true", "loot = false"))
                    .expect(slice);
            }
        }
        let out = format!("out-figures-{loot}");
        let logic = inputs(&fixture, &mart.layer_file, &out, 2, true);
        pipeline::all(&logic).expect("the logic-only build");
        let index = placements::read(&logic.out)
            .expect("reads")
            .expect("the index");
        let figures = |id: u32| {
            let pid = index
                .placed
                .iter()
                .find(|p| p.reference.as_deref() == Some(&key(id)))
                .and_then(|p| p.pid)
                .expect("placed");
            let dir = logic.mod_dir().join("proto/critters");
            let list = std::fs::read_to_string(dir.join("critters.lst")).expect("the list");
            let file = list
                .lines()
                .nth((pid & 0xff_ffff) as usize - 1)
                .expect("listed");
            let bytes = std::fs::read(dir.join(file.trim())).expect("the prototype");
            let prototype =
                vault_formats::Prototype::parse_for(&bytes, vault_formats::GameProfile::Fallout2)
                    .expect("parses");
            let PrototypeData::Critter(critter) = prototype.data else {
                panic!("a critter prototype")
            };
            critter
        };
        let hound = figures(mini_mart::R_HOUND);
        assert_eq!(hound.base_stats[..7], [7, 6, 4, 2, 2, 9, 3], "loot {loot}");
        let stat = |index: usize| hound.base_stats[index] + hound.bonus_stats[index];
        assert_eq!(stat(emit::proto::stat::MAX_HIT_POINTS), hit_points);
        assert_eq!(stat(emit::proto::stat::MELEE_DAMAGE), blow);
        // Combat skill 80 over the untrained 65 + (9 + 7) / 2.
        assert_eq!(hound.skills[Skill::Unarmed.index()], 80 - 73);
        assert_eq!(hound.body, emit::critter::BODY_QUADRUPED);
        assert_eq!((hound.kill_category, hound.experience), (11, experience));
        // A person is none of this.
        let raider = figures(mini_mart::R_RAIDERS[0]);
        assert_eq!(raider.body, emit::proto::BODY_BIPED);
        // Side by side with the shop's people, not with the raiders.
        assert_ne!(hound.team, 0);
    }
}

/// A level rule (contracts 14.59) picks the list entry whose statistics the
/// people and creatures of its area have; their goods follow only with
/// `goods`, and an encounter zone's least level counts only up to
/// `zone_up_to`.
#[test]
fn a_level_rule_picks_the_entry_and_its_switch_the_goods() {
    use emit::proto::stat;
    use vault_formats::map::MapFile;
    use vault_formats::pro::PrototypeData;
    use vault_formats::{
        ByteSource, GameProfile, LayeredVfs, LocalPrototypeCatalog, MemoryDir, Prototype, Vfs,
    };

    let fixture = common::fixture();
    let sim = fixture.root.path().join("sim");
    let mart = mini_mart::write_sim(&sim);
    /// Hit points and strength, by reference, and the pieces a raider has.
    type Met = (BTreeMap<u32, (i32, i32)>, Vec<usize>);
    let people = [
        mini_mart::R_RAIDERS[0],
        mini_mart::R_HOUND,
        mini_mart::R_GUNNER,
    ];
    let build = |name: &str, rules: &str| -> (Met, BTreeMap<String, Vec<u8>>) {
        let mut logic = inputs(&fixture, &mart.layer_file, name, 2, true);
        let table = sim.join(format!("{name}.toml"));
        std::fs::write(&table, rules).expect("the table");
        logic.rebalance = Some(table);
        pipeline::all(&logic).expect("the logic-only build");
        let index = placements::read(&logic.out)
            .expect("reads")
            .expect("the index");
        let placed = |id: u32| {
            index
                .placed
                .iter()
                .find(|p| p.reference.as_deref() == Some(&key(id)))
                .expect("placed")
        };
        let dir = logic.mod_dir();
        let list =
            std::fs::read_to_string(dir.join("proto/critters/critters.lst")).expect("the list");
        let figures = people
            .iter()
            .map(|id| {
                let pid = placed(*id).pid.expect("a prototype");
                let file = list.lines().nth((pid & 0xff_ffff) as usize - 1);
                let path = dir
                    .join("proto/critters")
                    .join(file.expect("listed").trim());
                let bytes = std::fs::read(path).expect("the prototype");
                let parsed = Prototype::parse_for(&bytes, GameProfile::Fallout2).expect("parses");
                let PrototypeData::Critter(critter) = parsed.data else {
                    panic!("a critter prototype")
                };
                let of = |i: usize| critter.base_stats[i] + critter.bonus_stats[i];
                (*id, (of(stat::MAX_HIT_POINTS), critter.base_stats[0]))
            })
            .collect();
        // The raider's inventory, whatever it holds or wears included.
        let files = tree_of(&dir);
        let layer = MemoryDir::new(
            files
                .iter()
                .map(|(path, bytes)| (path.clone(), ByteSource::new(bytes.clone()).unwrap())),
        )
        .expect("the layer");
        let vfs = LayeredVfs::new(
            Arc::new(MemoryDir::new(Vec::<(String, ByteSource)>::new()).expect("empty")),
            vec![vault_formats::ModLayer::from_tree("test", layer)],
        );
        let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
        let raider = placed(people[0]);
        let bytes = vfs
            .read(&format!("maps/{}.map", raider.map))
            .expect("the map");
        let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2).expect("parses");
        let goods = map
            .objects
            .elevations
            .iter()
            .flatten()
            .find(|o| Some(o.id) == raider.object_id.map(|id| id as _))
            .expect("the raider")
            .inventory
            .iter()
            .map(|e| e.quantity as usize)
            .collect();
        ((figures, goods), files)
    };
    let (today, tree) = build("none", "");
    let everywhere = |rule: &str| format!("[[convert.levels]]\narea = \"mmstore*\"\n{rule}\n");
    // Level 1, a zone that is not asked for, and another map's rule change
    // nothing, not a byte.
    for (name, rules) in [
        ("one", everywhere("level = 1\ngoods = true")),
        (
            "other",
            everywhere("level = 10").replace("mmstore*", "mmlot"),
        ),
    ] {
        assert!(build(name, &rules).1 == tree, "{name}: another build");
    }
    // Level 10: both lists' second entries, the raider's goods as they were;
    // the gunner comes from no list.
    let (ten, _) = build("ten", &everywhere("level = 10"));
    for id in &people[..2] {
        assert!(ten.0[id].0 > today.0[id].0, "{id:x}: {ten:?} {today:?}");
    }
    assert_eq!((today.0[&people[1]].1, ten.0[&people[1]].1), (7, 9));
    assert_eq!(ten.0[&people[2]], today.0[&people[2]]);
    assert_eq!(ten.1, today.1);
    // Below the second entry's level: the first.
    assert_eq!(build("nine", &everywhere("level = 9")).0, today);
    // The switch: the same statistics, other goods.
    let (goods, _) = build("goods", &everywhere("level = 10\ngoods = true"));
    assert_eq!(goods.0, ten.0);
    assert_eq!((today.1.len(), goods.1.len()), (1, 3));
    // The store's zone begins at 12: up to 9 it does not reach the entry.
    assert_eq!(build("zone9", &everywhere("zone_up_to = 9")).0, today);
    assert_eq!(build("zone20", &everywhere("zone_up_to = 20")).0, ten);
}
