//! A small synthetic hall for scripted activations of objects (invented,
//! not any record of a game): a scripted teleport door (the gate), a
//! teleport door with no script (the hatch), and a switch activator whose
//! `GameMode` block activates either door for the player, driven by four
//! globals. Everything in it is invented; the names are the test's own.
//!
//! - The gate's `OnActivate`: when the player is the action reference, it
//!   counts the use in `TDUses` and, unless `TDHold` is set, does its
//!   default action (`Activate`). Its `GameMode`: `TDKnock` 1 activates it
//!   for the player running its `OnActivate` (`Activate player 1`), 2 does
//!   its default action (`Activate player`).
//! - The switch's `GameMode`: `TDGo` 1 activates the gate for the player
//!   (`TDGateRef.Activate player`), 2 the hatch.
//! - The map stage's exits: each door has an exit grid two hexes from it.

use std::sync::atomic::{AtomicU32, Ordering};

use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, FormId, LocalVariable, PlacedKind, PlacedRef, RawRecord, Script, ScriptReference, World,
};

use crate::ir::{FormKey, HexAt, Module, PlacedObject, Placement, SimConfig, SimSlice};

/// The plugin's file name.
pub const PLUGIN: &str = "TestDoors.esm";

/// The map the hall is placed on.
pub const MAP: &str = "tdhall";
/// Its map number.
pub const MAP_NUMBER: u32 = 3;
/// The map both doors lead to.
pub const OTHER: &str = "tdyard";

/// The hall's form ids (local ids of [`PLUGIN`]).
pub mod forms {
    #![allow(missing_docs)]
    pub const GATE: u32 = 0x800;
    pub const HATCH: u32 = 0x801;
    pub const SWITCH: u32 = 0x802;
    pub const GATE_SCRIPT: u32 = 0x810;
    pub const SWITCH_SCRIPT: u32 = 0x811;
    pub const GO: u32 = 0x820;
    pub const KNOCK: u32 = 0x821;
    pub const USES: u32 = 0x822;
    pub const HOLD: u32 = 0x823;
    pub const WORLD: u32 = 0x900;
    pub const CELL: u32 = 0x901;
    pub const R_GATE: u32 = 0xC01;
    pub const R_HATCH: u32 = 0xC02;
    pub const R_SWITCH: u32 = 0xC03;
}

use forms::*;

/// Hexes of the placed references and of the doors' exit grids.
pub mod hexes {
    #![allow(missing_docs)]
    pub const GATE: u32 = 20_100;
    pub const GATE_GRID: u32 = 20_102;
    pub const HATCH: u32 = 20_300;
    pub const HATCH_GRID: u32 = 20_302;
    pub const SWITCH: u32 = 20_500;
}

/// The form key of a local id of the hall plugin.
pub fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

const GATE_SOURCE: &str = "scn TDGateScript\n\
short uses\n\
\n\
begin OnActivate\n\
\tif IsActionRef player == 1\n\
\t\tset uses to uses + 1\n\
\t\tset TDUses to uses\n\
\t\tif TDHold == 0\n\
\t\t\tActivate\n\
\t\tendif\n\
\tendif\n\
end\n\
\n\
begin GameMode\n\
\tif TDKnock == 1\n\
\t\tset TDKnock to 0\n\
\t\tActivate player 1\n\
\telseif TDKnock == 2\n\
\t\tset TDKnock to 0\n\
\t\tActivate player\n\
\tendif\n\
end\n";

const SWITCH_SOURCE: &str = "scn TDSwitchScript\n\
\n\
begin GameMode\n\
\tif TDGo == 1\n\
\t\tset TDGo to 0\n\
\t\tTDGateRef.Activate player\n\
\telseif TDGo == 2\n\
\t\tset TDGo to 0\n\
\t\tTDHatchRef.Activate player\n\
\tendif\n\
end\n";

fn zstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn records(p: &mut PluginBuilder) {
    p.add_raw(
        RawRecord::new(b"DOOR", GATE)
            .with(b"EDID", zstr("TDGate"))
            .with(b"SCRI", GATE_SCRIPT.to_le_bytes().to_vec()),
    );
    p.add_raw(RawRecord::new(b"DOOR", HATCH).with(b"EDID", zstr("TDHatch")));
    p.add_raw(
        RawRecord::new(b"ACTI", SWITCH)
            .with(b"EDID", zstr("TDSwitch"))
            .with(b"SCRI", SWITCH_SCRIPT.to_le_bytes().to_vec()),
    );
    for (form, name) in [
        (GO, "TDGo"),
        (KNOCK, "TDKnock"),
        (USES, "TDUses"),
        (HOLD, "TDHold"),
    ] {
        p.add_raw(
            RawRecord::new(b"GLOB", form)
                .with(b"EDID", zstr(name))
                .with(b"FNAM", vec![b's'])
                .with(b"FLTV", 0.0f32.to_le_bytes().to_vec()),
        );
    }
    let mut script = Script::new(GATE_SCRIPT, "TDGateScript", GATE_SOURCE);
    script.body.references = [USES, HOLD, KNOCK]
        .iter()
        .map(|&r| ScriptReference::Form(FormId(r)))
        .collect();
    script.body.locals = vec![LocalVariable {
        index: 1,
        flags: 1,
        name: Some("uses".into()),
    }];
    p.add(script);
    let mut script = Script::new(SWITCH_SCRIPT, "TDSwitchScript", SWITCH_SOURCE);
    script.body.references = [GO, R_GATE, R_HATCH]
        .iter()
        .map(|&r| ScriptReference::Form(FormId(r)))
        .collect();
    p.add(script);
}

fn references() -> Vec<PlacedRef> {
    let at = |i: u32| [100.0 + 150.0 * i as f32, 300.0, 0.0];
    let named = |form: u32, base: u32, i: u32, edid: &str| {
        let mut r = PlacedRef::new(PlacedKind::Object, form, base, at(i), [0.0; 3]);
        r.common.editor_id = Some(edid.to_owned());
        r
    };
    vec![
        named(R_GATE, GATE, 1, "TDGateRef"),
        named(R_HATCH, HATCH, 2, "TDHatchRef"),
        named(R_SWITCH, SWITCH, 3, "TDSwitchRef"),
    ]
}

/// The hall plugin's bytes.
pub fn plugin() -> Vec<u8> {
    let mut plugin = PluginBuilder::new();
    plugin
        .version(FALLOUT3_PLUGIN_VERSION)
        .master_file(true)
        .author("transpile testkit");
    records(&mut plugin);
    let mut cell = CellSpec::new(Cell::exterior(CELL, 0, 0));
    cell.temporary = references();
    plugin.world(WorldSpec::new(World::new(WORLD, "TDWorld")).with_cell(cell));
    plugin.build()
}

/// What the map stage would place: both doors and the switch, and each
/// door's exit grid to [`OTHER`].
pub fn slice() -> SimSlice {
    use crate::ir::PlacedKind::*;
    let placed = [
        (R_GATE, GATE, Door, hexes::GATE),
        (R_HATCH, HATCH, Door, hexes::HATCH),
        (R_SWITCH, SWITCH, Scenery, hexes::SWITCH),
    ];
    let objects: Vec<PlacedObject> = placed
        .iter()
        .enumerate()
        .map(|(i, &(reference, base, kind, hex))| PlacedObject {
            map: MAP.into(),
            map_number: MAP_NUMBER,
            elevation: 0,
            hex,
            kind,
            object_id: Some(i as u32 + 1),
            reference: Some(key(reference)),
            base: Some(key(base)),
            ..PlacedObject::default()
        })
        .collect();
    let grid = |hex| HexAt { elevation: 0, hex };
    let mut slice = SimSlice {
        name: "testdoors".into(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    };
    // As the map stage writes them: the doors' own hexes, and their grids.
    slice.exits.insert(
        MAP.into(),
        vec![
            (key(R_GATE), grid(hexes::GATE), OTHER.into()),
            (key(R_HATCH), grid(hexes::HATCH), OTHER.into()),
        ],
    );
    slice.door_grids.insert(
        MAP.into(),
        vec![
            (key(R_GATE), grid(hexes::GATE_GRID)),
            (key(R_HATCH), grid(hexes::HATCH_GRID)),
        ],
    );
    slice
}

/// Builds the hall: writes the plugin, extracts it with `mir` into a
/// fresh temporary directory, builds the module and removes the directory.
///
/// # Panics
///
/// When the directory cannot be written, or the extraction or the build
/// fails: the testkit is for tests.
pub fn module() -> Module {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "transpile-testkit-doors-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("Data");
    std::fs::create_dir_all(&data).expect("testkit: create Data");
    std::fs::write(data.join(PLUGIN), plugin()).expect("testkit: write the plugin");
    let out = dir.join("mir");
    mir::extract(&mir::ExtractOptions {
        data_dir: data,
        plugins: vec![PLUGIN.to_owned()],
        out: out.clone(),
        slice: mir::Slice {
            name: "testdoors".into(),
            worldspace: "TDWorld".into(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: mir::RawStore::All,
    })
    .expect("testkit: extract the hall");
    let mir = mir::Mir::open(&out).expect("testkit: open the MIR");
    let module =
        crate::build(&mir, &slice(), &SimConfig::default()).expect("testkit: build the hall");
    drop(mir);
    let _ = std::fs::remove_dir_all(&dir);
    module
}
