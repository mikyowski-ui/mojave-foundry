//! Unscripted water activators (`ACTI` `WNAM` -> `WATR` `XNAM` -> `SPEL`,
//! contracts 14.170): parsed with the shared `transpile::effects` rules,
//! scaled through `emit::rebalance::aid_spec`, and runnable repeatedly in the
//! VM. Scripted activators with `WNAM` keep their own script. Synthetic data.

mod rt_support;

use std::collections::BTreeMap;

use fnv_esm::fixture::{CellSpec, PluginBuilder, WorldSpec};
use fnv_esm::{Cell, PlacedKind as EsmPlacedKind, PlacedRef, RawRecord, Script, World};
use transpile::ir::{
    BaseFiles, FormKey, PlacedKind, PlacedObject, Placement, SimConfig, SimId, SimKind, SimSlice,
};
use transpile::lowered::{HealthScale, LowerFacts, ScriptRows};

const CLEAN_SINK: u32 = 0x800;
const DIRTY_PIPE: u32 = 0x801;
const SCRIPTED_VALVE: u32 = 0x802;
const VALVE_SCRIPT: u32 = 0x803;
const WATER_CLEAN: u32 = 0x810;
const WATER_DIRTY: u32 = 0x811;
const SPELL_CLEAN: u32 = 0x820;
const SPELL_DIRTY: u32 = 0x821;
const MGEF_HEAL: u32 = 0x830;
const MGEF_RAD: u32 = 0x831;
const MGEF_THIRST: u32 = 0x832;
const R_CLEAN: u32 = 0x900;
const R_DIRTY: u32 = 0x901;
const R_SCRIPTED: u32 = 0x902;

fn ctda_eq(func: u16, value: f32) -> Vec<u8> {
    let mut b = vec![0u8; 28];
    b[4..8].copy_from_slice(&value.to_le_bytes());
    b[8..12].copy_from_slice(&u32::from(func).to_le_bytes());
    b
}

fn efit(mag: u32, dur: u32, av: u32) -> Vec<u8> {
    let mut b = vec![0u8; 20];
    b[0..4].copy_from_slice(&mag.to_le_bytes());
    b[8..12].copy_from_slice(&dur.to_le_bytes());
    b[16..20].copy_from_slice(&av.to_le_bytes());
    b
}

fn mgef(id: u32, edid: &str, flags: u32) -> RawRecord {
    let mut data = vec![0u8; 68];
    data[0..4].copy_from_slice(&flags.to_le_bytes());
    RawRecord::new(b"MGEF", id)
        .with(b"EDID", format!("{edid}\0").into_bytes())
        .with(b"DATA", data)
}

#[test]
fn unscripted_water_activators_heal_and_irradiate_through_shared_aid_rule() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("Data");
    let mir_dir = tmp.path().join("mir");
    std::fs::create_dir_all(&data).unwrap();

    let mut plugin = PluginBuilder::new();
    plugin.master_file(true).version(1.34);
    plugin.add_raw(mgef(MGEF_HEAL, "RestoreHealth", 0));
    plugin.add_raw(mgef(MGEF_RAD, "DamageRadiationLevel", 0x4));
    plugin.add_raw(mgef(MGEF_THIRST, "RestoreDehydrationLevel", 0));
    plugin.add_raw(
        RawRecord::new(b"SPEL", SPELL_CLEAN)
            .with(b"EDID", b"TestWaterClean\0".to_vec())
            .with(b"EFID", MGEF_HEAL.to_le_bytes().to_vec())
            .with(b"EFIT", efit(30, 0, 16))
            .with(b"EFID", MGEF_THIRST.to_le_bytes().to_vec())
            .with(b"EFIT", efit(200, 0, 73))
            // IsHardcore == 1: filtered out outside Hardcore.
            .with(b"CTDA", ctda_eq(586, 1.0)),
    );
    plugin.add_raw(
        RawRecord::new(b"SPEL", SPELL_DIRTY)
            .with(b"EDID", b"TestWaterDirty\0".to_vec())
            .with(b"EFID", MGEF_RAD.to_le_bytes().to_vec())
            .with(b"EFIT", efit(10, 0, 54))
            .with(b"EFID", MGEF_HEAL.to_le_bytes().to_vec())
            .with(b"EFIT", efit(20, 0, 16)),
    );
    plugin.add_raw(
        RawRecord::new(b"WATR", WATER_CLEAN)
            .with(b"EDID", b"TestCleanWater\0".to_vec())
            .with(b"XNAM", SPELL_CLEAN.to_le_bytes().to_vec()),
    );
    plugin.add_raw(
        RawRecord::new(b"WATR", WATER_DIRTY)
            .with(b"EDID", b"TestDirtyWater\0".to_vec())
            .with(b"XNAM", SPELL_DIRTY.to_le_bytes().to_vec()),
    );
    plugin.add(Script::new(
        VALVE_SCRIPT,
        "TestValveScript",
        "scn TestValveScript\nbegin OnActivate\nend\n",
    ));
    plugin.add_raw(
        RawRecord::new(b"ACTI", CLEAN_SINK)
            .with(b"EDID", b"TestCleanSink\0".to_vec())
            .with(b"WNAM", WATER_CLEAN.to_le_bytes().to_vec()),
    );
    plugin.add_raw(
        RawRecord::new(b"ACTI", DIRTY_PIPE)
            .with(b"EDID", b"TestDirtyPipe\0".to_vec())
            .with(b"WNAM", WATER_DIRTY.to_le_bytes().to_vec()),
    );
    plugin.add_raw(
        RawRecord::new(b"ACTI", SCRIPTED_VALVE)
            .with(b"EDID", b"TestScriptedValve\0".to_vec())
            .with(b"SCRI", VALVE_SCRIPT.to_le_bytes().to_vec())
            .with(b"WNAM", WATER_DIRTY.to_le_bytes().to_vec()),
    );
    let cell = CellSpec::new(Cell::exterior(0x101, 0, 0))
        .with_temporary(PlacedRef::new(
            EsmPlacedKind::Object,
            R_CLEAN,
            CLEAN_SINK,
            [0.0; 3],
            [0.0; 3],
        ))
        .with_temporary(PlacedRef::new(
            EsmPlacedKind::Object,
            R_DIRTY,
            DIRTY_PIPE,
            [100.0, 0.0, 0.0],
            [0.0; 3],
        ))
        .with_temporary(PlacedRef::new(
            EsmPlacedKind::Object,
            R_SCRIPTED,
            SCRIPTED_VALVE,
            [200.0, 0.0, 0.0],
            [0.0; 3],
        ));
    plugin.world(WorldSpec::new(World::new(0x100, "TestWorld")).with_cell(cell));
    std::fs::write(data.join("Test.esm"), plugin.build()).unwrap();
    mir::extract(&mir::ExtractOptions {
        data_dir: data,
        plugins: vec!["Test.esm".to_owned()],
        out: mir_dir.clone(),
        slice: mir::Slice {
            name: "test".to_owned(),
            worldspace: "TestWorld".to_owned(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: mir::RawStore::All,
    })
    .unwrap();
    let mir = mir::Mir::open(&mir_dir).unwrap();

    let key = |id: u32| FormKey::new("test.esm", id);
    let placed = |r: u32, base: u32, obj_id: u32, pid: u32, hex: u32| PlacedObject {
        map: "test".to_owned(),
        map_number: 1,
        elevation: 0,
        hex,
        object_id: Some(obj_id),
        pid: Some(pid),
        kind: PlacedKind::Scenery,
        reference: Some(key(r)),
        base: Some(key(base)),
        ..PlacedObject::default()
    };
    let slice = SimSlice {
        placement: Placement::new(vec![
            placed(R_CLEAN, CLEAN_SINK, 1, 0x0200_0001, 100),
            placed(R_DIRTY, DIRTY_PIPE, 2, 0x0200_0002, 101),
            placed(R_SCRIPTED, SCRIPTED_VALVE, 3, 0x0200_0003, 102),
        ]),
        ..SimSlice::default()
    };

    let source = transpile::source::load(&mir, &slice).unwrap();
    assert_eq!(
        source.water_sources.get(&key(CLEAN_SINK)).copied(),
        Some(transpile::effects::WaterEffect {
            health: 30,
            radiation: 0,
        })
    );
    assert_eq!(
        source.water_sources.get(&key(DIRTY_PIPE)).copied(),
        Some(transpile::effects::WaterEffect {
            health: 20,
            radiation: -10,
        })
    );
    // Scripted water activator keeps its own script and is excluded.
    assert!(!source.water_sources.contains_key(&key(SCRIPTED_VALVE)));

    let module = transpile::build_module(&source, &slice, &SimConfig::default()).unwrap();
    let mut facts = LowerFacts::of_slice(&slice);
    facts.script_rows = ScriptRows::Manifest {
        key: Some("test".to_owned()),
    };
    facts.health = HealthScale {
        aid_health: 0.5,
        rads: 0.5,
        ..HealthScale::default()
    };
    let valve_script = SimId::of(SimKind::Script, &key(VALVE_SCRIPT));
    assert!(module.scripts.contains_key(&valve_script));
    facts.base_scripts = BTreeMap::from([(key(SCRIPTED_VALVE), valve_script)]);
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();

    let run_use = |base: u32| -> rt_support::World {
        let plan = out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "object" && p.owner == key(base).to_string())
            .unwrap_or_else(|| panic!("no object program for {base:#x}"));
        let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let mut world = rt_support::World::new(&module, plan.local_vars as usize);
        world.self_obj = 200;
        world.source_obj = rt_support::DUDE;
        let mut inst = rt_support::Instance::load(&plan.stem, bytes, &mut world);
        if inst.has("use_p_proc") {
            inst.call(&mut world, "use_p_proc");
            inst.call(&mut world, "use_p_proc");
        }
        world
    };

    let dude = rt_support::DUDE as i32;

    // Clean sink: +15 HP on both uses (30 * 0.5), no radiation, hardcore thirst filtered out.
    let clean = run_use(CLEAN_SINK);
    assert_eq!(clean.calls_of("script_overrides").len(), 2);
    assert_eq!(
        clean.calls_of("critter_heal"),
        vec![vec![dude, 15], vec![dude, 15]]
    );
    assert!(clean.calls_of("radiation_inc").is_empty());
    assert!(clean.calls_of("radiation_dec").is_empty());

    // Dirty pipe: +10 HP (20 * 0.5) and +5 rad (10 * 0.5) on both uses.
    let dirty = run_use(DIRTY_PIPE);
    assert_eq!(dirty.calls_of("script_overrides").len(), 2);
    assert_eq!(
        dirty.calls_of("critter_heal"),
        vec![vec![dude, 10], vec![dude, 10]]
    );
    assert_eq!(
        dirty.calls_of("radiation_inc"),
        vec![vec![dude, 5], vec![dude, 5]]
    );

    // Scripted valve: keeps its own script (no water heal/rad injected).
    let scripted = run_use(SCRIPTED_VALVE);
    assert!(scripted.calls_of("critter_heal").is_empty());
    assert!(scripted.calls_of("radiation_inc").is_empty());
}
