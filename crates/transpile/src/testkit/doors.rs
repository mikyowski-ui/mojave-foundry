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
//!   (`TDGateRef.Activate player`), 2 the hatch, 3 and 4 set both doors
//!   destroyed and whole again, 5 counts the destroyed ones in `TDUses`,
//!   6 activates the vault for the player, 7 for itself, 8 the second
//!   vault for the player by a variable, the only way it is ever named.
//! - The vaults, a scripted teleport door: its `OnActivate` refuses the player
//!   (100 more in `TDUses`) and does its default action for anybody else.
//! - The hall door puts the player off (100 more) and does its default action
//!   for itself (1000 more): `TDGo` 10 activates it by a variable, for nobody.
//!   Put off, the player is remembered with the door itself (`GetSelf`) in the
//!   quest `TDKeeper`, whose own program activates the door a moment later.
//! - Pods, one base: at `TDGo` 9 each activates the vault it is linked to
//!   for the player. Two have a hex to themselves, one stands over the first
//!   on the next elevation, two share a hex and are linked to different
//!   vaults, one has no link.
//! - Two plants: the player who picks one counts in `TDUses` and the plant
//!   sets itself destroyed.
//! - The map stage's exits: each door has an exit grid two hexes from it.

use std::sync::atomic::{AtomicU32, Ordering};

use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, FormId, LocalVariable, PlacedKind, PlacedRef, Quest, RawRecord, Script, ScriptReference,
    World,
};

use crate::error::TranspileError;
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
    pub const PLANT: u32 = 0x803;
    pub const VAULT: u32 = 0x804;
    pub const POD: u32 = 0x805;
    pub const POD_SCRIPT: u32 = 0x814;
    pub const GATE_SCRIPT: u32 = 0x810;
    pub const SWITCH_SCRIPT: u32 = 0x811;
    pub const PLANT_SCRIPT: u32 = 0x812;
    pub const VAULT_SCRIPT: u32 = 0x813;
    pub const HALL: u32 = 0x806;
    pub const HALL_SCRIPT: u32 = 0x815;
    pub const KEEPER: u32 = 0x830;
    pub const KEEPER_SCRIPT: u32 = 0x831;
    pub const GO: u32 = 0x820;
    pub const KNOCK: u32 = 0x821;
    pub const USES: u32 = 0x822;
    pub const HOLD: u32 = 0x823;
    pub const WORLD: u32 = 0x900;
    pub const CELL: u32 = 0x901;
    pub const R_GATE: u32 = 0xC01;
    pub const R_HATCH: u32 = 0xC02;
    pub const R_SWITCH: u32 = 0xC03;
    pub const R_PLANT: u32 = 0xC04;
    pub const R_PLANT_2: u32 = 0xC05;
    pub const R_VAULT: u32 = 0xC06;
    pub const R_VAULT_2: u32 = 0xC07;
    pub const R_HALL: u32 = 0xC08;
    pub const R_HALL_2: u32 = 0xC09;
    pub const R_PODS: [u32; 6] = [0xC10, 0xC11, 0xC12, 0xC13, 0xC14, 0xC15];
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
    pub const PLANT: u32 = 20_700;
    pub const PLANT_2: u32 = 20_900;
    pub const VAULT: u32 = 21_100;
    pub const VAULT_GRID: u32 = 21_102;
    pub const VAULT_2: u32 = 21_300;
    pub const VAULT_2_GRID: u32 = 21_302;
    pub const HALL: u32 = 22_300;
    pub const HALL_GRID: u32 = 22_302;
    pub const POD: u32 = 21_500;
    pub const POD_2: u32 = 21_700;
    pub const POD_SHARED: u32 = 21_900;
    pub const POD_UNLINKED: u32 = 22_100;
    pub const HALL_2: u32 = 22_500;
    pub const HALL_2_GRID: u32 = 22_502;
}

/// Each pod: its reference, hex, elevation and the vault it is linked to.
const PODS: [(u32, u32, u8, Option<u32>); 6] = [
    (R_PODS[0], hexes::POD, 0, Some(R_VAULT)),
    (R_PODS[1], hexes::POD_2, 0, Some(R_VAULT_2)),
    (R_PODS[2], hexes::POD, 1, Some(R_VAULT_2)),
    (R_PODS[3], hexes::POD_SHARED, 0, Some(R_VAULT)),
    (R_PODS[4], hexes::POD_SHARED, 0, Some(R_VAULT_2)),
    (R_PODS[5], hexes::POD_UNLINKED, 0, None),
];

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
ref there\n\
ref later\n\
\n\
begin GameMode\n\
\tif TDGo == 1\n\
\t\tset TDGo to 0\n\
\t\tTDGateRef.Activate player\n\
\telseif TDGo == 2\n\
\t\tset TDGo to 0\n\
\t\tTDHatchRef.Activate player\n\
\telseif TDGo == 3\n\
\t\tset TDGo to 0\n\
\t\tTDGateRef.SetDestroyed 1\n\
\t\tTDHatchRef.SetDestroyed 1\n\
\telseif TDGo == 4\n\
\t\tset TDGo to 0\n\
\t\tTDGateRef.SetDestroyed 0\n\
\t\tTDHatchRef.SetDestroyed 0\n\
\telseif TDGo == 5\n\
\t\tset TDGo to 0\n\
\t\tset TDUses to 10 + TDGateRef.GetDestroyed + TDHatchRef.GetDestroyed\n\
\telseif TDGo == 6\n\
\t\tset TDGo to 0\n\
\t\tTDVaultRef.Activate player\n\
\telseif TDGo == 7\n\
\t\tset TDGo to 0\n\
\t\tTDVaultRef.Activate TDSwitchRef\n\
\telseif TDGo == 8\n\
\t\tset TDGo to 0\n\
\t\tset there to TDVault2Ref\n\
\t\tthere.Activate player\n\
\telseif TDGo == 10\n\
\t\tset TDGo to 0\n\
\t\tset later to TDHallRef\n\
\t\tlater.Activate\n\
\tendif\n\
end\n";

const POD_SOURCE: &str = "scn TDPodScript\n\
ref myLink\n\
begin GameMode\n\
\tif TDGo == 9\n\
\t\tset TDGo to 0\n\
\t\tset myLink to GetLinkedRef\n\
\t\tmyLink.Activate player\n\
\tendif\n\
end\n";

const VAULT_SOURCE: &str = "scn TDVaultScript\n\
begin OnActivate\n\
\tif IsActionRef player == 1\n\
\t\tset TDUses to TDUses + 100\n\
\telse\n\
\t\tset TDUses to TDUses + 1000\n\
\t\tActivate\n\
\tendif\n\
end\n";

const HALL_SOURCE: &str = "scn TDHallScript\n\
ref rSelf\n\
ref rOld\n\
begin OnActivate\n\
\tset rSelf to GetSelf\n\
\tif IsActionRef player == 1\n\
\t\tset TDUses to TDUses + 100\n\
\t\tset rOld to TDKeeper.rKept\n\
\t\tif rOld == TDHallRef\n\
\t\t\tset TDKeeper.nOld to 1\n\
\t\telseif rOld == TDHall2Ref\n\
\t\t\tset TDKeeper.nOld to 2\n\
\t\tendif\n\
\t\tset TDKeeper.rKept to GetSelf\n\
\t\tset TDKeeper.rCopied to rSelf\n\
\t\tif TDKeeper.rKept == GetSelf\n\
\t\t\tset TDKeeper.nMine to 1\n\
\t\tendif\n\
\t\tset TDKeeper.nAsk to 1\n\
\telseif IsActionRef rSelf\n\
\t\tset TDUses to TDUses + 1000\n\
\t\tActivate\n\
\tendif\n\
end\n";

/// Another program than the door's reads what the door stored of itself.
const KEEPER_SOURCE: &str = "scn TDKeeperScript\n\
ref rKept\n\
ref rCopied\n\
ref rMine\n\
short nAsk\n\
short nSaw\n\
short nMine\n\
short nOld\n\
begin GameMode\n\
\tif nAsk == 1\n\
\t\tset nAsk to 0\n\
\t\tset nSaw to 0\n\
\t\tset rMine to rKept\n\
\t\tif rKept == TDHallRef\n\
\t\t\tset nSaw to nSaw + 1\n\
\t\tendif\n\
\t\tif rKept == TDHall2Ref\n\
\t\t\tset nSaw to nSaw + 2\n\
\t\tendif\n\
\t\tif rKept != 0\n\
\t\t\tset nSaw to nSaw + 4\n\
\t\tendif\n\
\t\tif rMine == rCopied\n\
\t\t\tset nSaw to nSaw + 8\n\
\t\tendif\n\
\t\tif nMine == 1\n\
\t\t\tset nSaw to nSaw + 16\n\
\t\tendif\n\
\t\tif rMine.GetDistance TDHallRef < 2000\n\
\t\t\tset nSaw to nSaw + 32\n\
\t\tendif\n\
\t\tset TDKnock to nSaw\n\
\t\trMine.Activate\n\
\tendif\n\
end\n";

const PLANT_SOURCE: &str = "scn TDPlantScript\n\
begin OnActivate\n\
\tif IsActionRef player == 1\n\
\t\tset TDUses to TDUses + 1\n\
\t\tSetDestroyed 1\n\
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
    p.add_raw(
        RawRecord::new(b"DOOR", VAULT)
            .with(b"EDID", zstr("TDVault"))
            .with(b"SCRI", VAULT_SCRIPT.to_le_bytes().to_vec()),
    );
    let mut script = Script::new(VAULT_SCRIPT, "TDVaultScript", VAULT_SOURCE);
    script.body.references = vec![ScriptReference::Form(FormId(USES))];
    p.add(script);
    p.add_raw(
        RawRecord::new(b"DOOR", HALL)
            .with(b"EDID", zstr("TDHall"))
            .with(b"SCRI", HALL_SCRIPT.to_le_bytes().to_vec()),
    );
    let mut script = Script::new(HALL_SCRIPT, "TDHallScript", HALL_SOURCE);
    script.body.references = [USES, KEEPER, R_HALL, R_HALL_2]
        .iter()
        .map(|&r| ScriptReference::Form(FormId(r)))
        .collect();
    script.body.locals = [(1, "rSelf"), (2, "rOld")]
        .map(|(index, name)| LocalVariable {
            index,
            flags: 0,
            name: Some(name.into()),
        })
        .to_vec();
    p.add(script);
    let mut quest = Quest::new(KEEPER, "TDKeeper", "");
    if let Some(data) = &mut quest.data {
        data.flags = 1;
    }
    quest.common.script = Some(FormId(KEEPER_SCRIPT));
    p.add(quest);
    let mut script = Script::new(KEEPER_SCRIPT, "TDKeeperScript", KEEPER_SOURCE);
    if let Some(header) = &mut script.body.header {
        header.script_type = 1; // a quest's
    }
    script.body.references = [R_HALL, R_HALL_2, KNOCK]
        .iter()
        .map(|&r| ScriptReference::Form(FormId(r)))
        .collect();
    script.body.locals = [
        (1, 0, "rKept"),
        (2, 0, "rCopied"),
        (3, 0, "rMine"),
        (4, 1, "nAsk"),
        (5, 1, "nSaw"),
        (6, 1, "nMine"),
        (7, 1, "nOld"),
    ]
    .map(|(index, flags, name)| LocalVariable {
        index,
        flags,
        name: Some(name.into()),
    })
    .to_vec();
    p.add(script);
    p.add_raw(
        RawRecord::new(b"ACTI", POD)
            .with(b"EDID", zstr("TDPod"))
            .with(b"SCRI", POD_SCRIPT.to_le_bytes().to_vec()),
    );
    let mut script = Script::new(POD_SCRIPT, "TDPodScript", POD_SOURCE);
    script.body.references = vec![ScriptReference::Form(FormId(GO))];
    script.body.locals = vec![LocalVariable {
        index: 1,
        flags: 0,
        name: Some("myLink".into()),
    }];
    p.add(script);
    p.add_raw(RawRecord::new(b"DOOR", HATCH).with(b"EDID", zstr("TDHatch")));
    p.add_raw(
        RawRecord::new(b"ACTI", SWITCH)
            .with(b"EDID", zstr("TDSwitch"))
            .with(b"SCRI", SWITCH_SCRIPT.to_le_bytes().to_vec()),
    );
    p.add_raw(
        RawRecord::new(b"ACTI", PLANT)
            .with(b"EDID", zstr("TDPlant"))
            .with(b"SCRI", PLANT_SCRIPT.to_le_bytes().to_vec()),
    );
    let mut script = Script::new(PLANT_SCRIPT, "TDPlantScript", PLANT_SOURCE);
    script.body.references = vec![ScriptReference::Form(FormId(USES))];
    p.add(script);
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
    script.body.references = [
        GO, R_GATE, R_HATCH, USES, R_VAULT, R_SWITCH, R_VAULT_2, R_HALL,
    ]
    .iter()
    .map(|&r| ScriptReference::Form(FormId(r)))
    .collect();
    script.body.locals = [(1, "there"), (2, "later")]
        .map(|(index, name)| LocalVariable {
            index,
            flags: 0,
            name: Some(name.into()),
        })
        .to_vec();
    p.add(script);
}

fn references() -> Vec<PlacedRef> {
    let at = |i: u32| [100.0 + 150.0 * i as f32, 300.0, 0.0];
    let named = |form: u32, base: u32, i: u32, edid: &str| {
        let mut r = PlacedRef::new(PlacedKind::Object, form, base, at(i), [0.0; 3]);
        r.common.editor_id = Some(edid.to_owned());
        r
    };
    let mut out = vec![
        named(R_GATE, GATE, 1, "TDGateRef"),
        named(R_HATCH, HATCH, 2, "TDHatchRef"),
        named(R_SWITCH, SWITCH, 3, "TDSwitchRef"),
        named(R_PLANT, PLANT, 4, "TDPlantRef"),
        named(R_PLANT_2, PLANT, 5, "TDPlant2Ref"),
        named(R_VAULT, VAULT, 6, "TDVaultRef"),
        named(R_VAULT_2, VAULT, 7, "TDVault2Ref"),
        named(R_HALL, HALL, 8, "TDHallRef"),
        named(R_HALL_2, HALL, 9, "TDHall2Ref"),
    ];
    for (i, (pod, _, _, link)) in (10..).zip(PODS) {
        let mut r = PlacedRef::new(PlacedKind::Object, pod, POD, at(i), [0.0; 3]);
        r.linked_ref = link.map(FormId);
        out.push(r);
    }
    out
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
    let mut placed = vec![
        (R_GATE, GATE, Door, hexes::GATE, 0),
        (R_HATCH, HATCH, Door, hexes::HATCH, 0),
        (R_SWITCH, SWITCH, Scenery, hexes::SWITCH, 0),
        (R_PLANT, PLANT, Scenery, hexes::PLANT, 0),
        (R_PLANT_2, PLANT, Scenery, hexes::PLANT_2, 0),
        (R_VAULT, VAULT, Door, hexes::VAULT, 0),
        (R_VAULT_2, VAULT, Door, hexes::VAULT_2, 0),
        (R_HALL, HALL, Door, hexes::HALL, 0),
        (R_HALL_2, HALL, Door, hexes::HALL_2, 0),
    ];
    placed.extend(PODS.map(|(pod, hex, level, _)| (pod, POD, Scenery, hex, level)));
    let objects: Vec<PlacedObject> = placed
        .iter()
        .enumerate()
        .map(
            |(i, &(reference, base, kind, hex, elevation))| PlacedObject {
                map: MAP.into(),
                map_number: MAP_NUMBER,
                elevation,
                hex,
                kind,
                object_id: Some(i as u32 + 1),
                reference: Some(key(reference)),
                base: Some(key(base)),
                ..PlacedObject::default()
            },
        )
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
            (key(R_VAULT), grid(hexes::VAULT), OTHER.into()),
            (key(R_VAULT_2), grid(hexes::VAULT_2), OTHER.into()),
            (key(R_HALL), grid(hexes::HALL), OTHER.into()),
            (key(R_HALL_2), grid(hexes::HALL_2), OTHER.into()),
        ],
    );
    // Open ground around the doors only.
    slice.walkable.insert(
        MAP.into(),
        vec![crate::ir::WalkMask {
            elevation: 0,
            hexes: (15_000..25_000).collect(),
        }],
    );
    slice.door_grids.insert(
        MAP.into(),
        vec![
            (key(R_GATE), grid(hexes::GATE_GRID)),
            (key(R_HATCH), grid(hexes::HATCH_GRID)),
            (key(R_VAULT), grid(hexes::VAULT_GRID)),
            (key(R_VAULT_2), grid(hexes::VAULT_2_GRID)),
            (key(R_HALL), grid(hexes::HALL_GRID)),
            (key(R_HALL_2), grid(hexes::HALL_2_GRID)),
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
    try_module(|_| {}).expect("testkit: build the hall")
}

/// [`module`] with a changed slice, and the build's own answer.
///
/// # Errors
///
/// What the build refuses.
///
/// # Panics
///
/// As [`module`].
pub fn try_module(change: impl FnOnce(&mut SimSlice)) -> Result<Module, TranspileError> {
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
    let mut slice = slice();
    change(&mut slice);
    let module = crate::build(&mir, &slice, &SimConfig::default());
    drop(mir);
    let _ = std::fs::remove_dir_all(&dir);
    module
}
