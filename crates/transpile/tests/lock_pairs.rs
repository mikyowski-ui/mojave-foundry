//! A locked door to another map has one lock for both its sides
//! (`transpile::lock_pairs`, contracts 14.77), on an invented yard and
//! cellar: the door's program run in the test VM on both maps.
//!
//! Everything is invented; no game data.

mod support;

use support::{DUDE, Instance, Obj, World};
use transpile::ir::{
    BaseFiles, FormKey, HexAt, Module, PlacedKind, PlacedLock, PlacedObject, Placement, SimConfig,
    SimId, SimKind, SimSlice, WalkMask,
};
use transpile::lowered::{LowerFacts, LowerOutput};
use transpile::runtime_state::lock_state_global;
use transpile::source::{SimSource, SourceBase, SourceBody, SourceName, SourceRef, SourceScript};

const PLUGIN: &str = "cellar.esm";
const DOOR: u32 = 0x110;
const KEY: u32 = 0x140;
const SWITCH: u32 = 0x150;
const SCRIPT: u32 = 0x160;
const R_OUT: u32 = 0x201;
const R_IN: u32 = 0x202;
const R_SPOT: u32 = 0x203;
const R_SWITCH: u32 = 0x204;
const YARD: (&str, u32) = ("lpyard", 1);
const CELLAR: (&str, u32) = ("lpcellar", 2);
const DOOR_PID: u32 = 0x0200_0110;
const SWITCH_PID: u32 = 0x0200_0150;
const KEY_PID: u32 = 0x0000_0140;
const GRID_PID: i32 = 0x0500_0010;
const OUT_HEX: u32 = 20_100;
const IN_HEX: u32 = 15_100;
const O_DOOR: u32 = 304;
const O_GRID: u32 = 305;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn placed(map: (&str, u32), reference: u32, hex: u32) -> PlacedObject {
    PlacedObject {
        map: map.0.to_owned(),
        map_number: map.1,
        elevation: 0,
        hex,
        kind: PlacedKind::Door,
        object_id: Some(4),
        pid: Some(DOOR_PID),
        reference: Some(key(reference)),
        base: Some(key(DOOR)),
        ..PlacedObject::default()
    }
}

struct Built {
    module: Module,
    out: LowerOutput,
}

/// The yard's side is locked with a key; `script` is what a switch in
/// the yard does.
fn build(script: Option<&str>) -> Built {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    for (id, sig, name) in [
        (DOOR, "DOOR", "LpDoor"),
        (KEY, "KEYM", "LpKey"),
        (SWITCH, "ACTI", "LpSwitch"),
        (SCRIPT, "SCPT", "LpSwitchScript"),
        (R_SWITCH, "REFR", "LpSwitchRef"),
        (R_OUT, "REFR", "LpOutRef"),
        (R_IN, "REFR", "LpInRef"),
        (R_SPOT, "REFR", "LpSpot"),
    ] {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    let lock = Some((50, Some(key(KEY))));
    for (reference, base, lock) in [
        (R_OUT, DOOR, lock),
        (R_IN, DOOR, None),
        (R_SPOT, DOOR, None),
        (R_SWITCH, SWITCH, None),
    ] {
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: None,
                base: Some(key(base)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: false,
                persistent: true,
                lock,
                cell: None,
                grid_cell: None,
            },
        );
        s.ref_bases.insert(key(reference), key(base));
    }
    s.bases.insert(
        key(DOOR),
        SourceBase {
            sig: "DOOR".to_owned(),
            editor_id: None,
            script: None,
        },
    );
    s.lock_pairs.insert(key(R_OUT), key(R_IN));
    if let Some(text) = script {
        s.bases.insert(
            key(SWITCH),
            SourceBase {
                sig: "ACTI".to_owned(),
                editor_id: None,
                script: Some(key(SCRIPT)),
            },
        );
        s.base_scripts.insert(key(SWITCH), key(SCRIPT));
        s.scripts.insert(
            key(SCRIPT),
            SourceScript {
                editor_id: Some("LpSwitchScript".to_owned()),
                script_type: 0,
                body: SourceBody {
                    source: format!("scn LpSwitchScript\nbegin OnActivate\n{text}\nend\n"),
                    vars: Vec::new(),
                    references: Vec::new(),
                },
            },
        );
    }
    let mut out = placed(YARD, R_OUT, OUT_HEX);
    out.lock = Some(PlacedLock {
        locked: true,
        level: 50,
        key: Some(key(KEY)),
        key_pid: Some(KEY_PID),
    });
    let mut spot = placed(CELLAR, R_SPOT, IN_HEX + 20);
    spot.marker = true;
    spot.object_id = None;
    let mut switch = placed(YARD, R_SWITCH, OUT_HEX + 40);
    switch.kind = PlacedKind::Scenery;
    switch.pid = Some(SWITCH_PID);
    switch.object_id = Some(5);
    switch.base = Some(key(SWITCH));
    let mut placement = Placement::new(vec![out, placed(CELLAR, R_IN, IN_HEX), spot, switch]);
    placement.sort();
    let mut slice = SimSlice {
        name: "cellar".to_owned(),
        placement,
        ..SimSlice::default()
    };
    for (map, door, hex) in [(YARD.0, R_OUT, OUT_HEX), (CELLAR.0, R_IN, IN_HEX)] {
        let grid = HexAt {
            elevation: 0,
            hex: hex + 2,
        };
        slice
            .door_grids
            .insert(map.to_owned(), vec![(key(door), grid)]);
        slice.walkable.insert(
            map.to_owned(),
            vec![WalkMask {
                elevation: 0,
                hexes: (14_000..22_000).collect(),
            }],
        );
    }
    let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(&slice);
    facts.pids.insert(key(KEY), KEY_PID);
    facts
        .base_scripts
        .insert(key(SWITCH), SimId::of(SimKind::Script, &key(SCRIPT)));
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    Built { module, out }
}

/// The game on one of the two maps, which has the door and its grid.
struct Run<'a> {
    built: &'a Built,
    world: World,
    state: usize,
}

impl<'a> Run<'a> {
    fn new(built: &'a Built) -> Self {
        let all = built.module.globals_in_allocation_order();
        let mut world = World::new(all.len() + 8, 64);
        for (i, g) in all.iter().enumerate() {
            world.globals[i] = g.initial;
        }
        let id = lock_state_global(&key(R_OUT));
        let state = all.iter().position(|g| g.id == id).expect("the state");
        // The maps' programs hold the slots of what other programs name.
        for plan in built.out.plan.programs.iter().filter(|p| p.kind == "map") {
            let bytes = &built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
            Instance::load("map", bytes, &mut world);
        }
        Self {
            built,
            world,
            state,
        }
    }

    /// A first visit to a map: the door locked as written, or as the map's
    /// program leaves it; then the door's own entry.
    fn go(&mut self, map: (&str, u32), hex: u32) -> Instance {
        self.world.map_index = map.1 as i32;
        let door = Obj {
            pid: DOOR_PID as i32,
            hex: hex as i32,
            locked: self.world.globals[self.state] == 1,
            ..Obj::default()
        };
        self.world.objects.insert(O_DOOR, door);
        let grid = Obj {
            pid: GRID_PID,
            hex: hex as i32 + 2,
            ..Obj::default()
        };
        self.world.objects.insert(O_GRID, grid);
        self.world.self_obj = O_DOOR;
        self.world.source_obj = DUDE;
        let mut program = self.program(DOOR);
        program.call(&mut self.world, "map_enter_p_proc");
        program
    }

    fn program(&mut self, owner: u32) -> Instance {
        let programs = &self.built.out.plan.programs;
        let plan = programs
            .iter()
            .find(|p| p.owner == key(owner).to_string())
            .unwrap_or_else(|| {
                panic!(
                    "{:?}",
                    programs
                        .iter()
                        .map(|p| (p.kind, &p.owner))
                        .collect::<Vec<_>>()
                )
            });
        let bytes = &self.built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        Instance::load("one", bytes, &mut self.world)
    }

    fn grid(&self) -> u32 {
        self.world.objects[&O_GRID].hex as u32
    }
}

/// The key opens the pair from either side; until then neither side lets the
/// player through.
#[test]
fn a_key_opens_both_sides() {
    let built = build(None);
    for (here, there) in [
        ((YARD, OUT_HEX), (CELLAR, IN_HEX)),
        ((CELLAR, IN_HEX), (YARD, OUT_HEX)),
    ] {
        let mut run = Run::new(&built);
        let mut door = run.go(here.0, here.1);
        assert_ne!(run.grid(), here.1 + 2, "held on {}", here.0.0);
        door.call(&mut run.world, "use_p_proc");
        assert_eq!(run.world.globals[run.state], 1, "no key, no way");
        let dude = run.world.objects.get_mut(&DUDE).unwrap();
        dude.inventory.push(KEY_PID as i32);
        door.call(&mut run.world, "use_p_proc");
        assert_eq!(run.world.globals[run.state], 0);
        assert!(!run.world.objects[&O_DOOR].locked);
        assert_eq!(run.grid(), here.1 + 2, "open on {}", here.0.0);
        run.go(there.0, there.1);
        assert_eq!(run.grid(), there.1 + 2, "and on {}", there.0.0);
    }
}

/// A script that opens the side without a lock opens the pair's.
#[test]
fn a_script_on_the_other_side_opens_the_same_lock() {
    let built = build(Some("LpInRef.Unlock"));
    let sides: Vec<_> = built.module.lock_pairs.iter().collect();
    assert_eq!(
        sides,
        [(&key(R_OUT), &key(R_OUT)), (&key(R_IN), &key(R_OUT))]
    );
    let other = lock_state_global(&key(R_IN));
    assert!(!built.module.globals.contains_key(&other), "one state");
    let mut run = Run::new(&built);
    run.go(CELLAR, IN_HEX);
    assert_ne!(run.grid(), IN_HEX + 2);
    let mut switch = run.program(SWITCH);
    switch.call(&mut run.world, "use_p_proc");
    assert_eq!(run.world.globals[run.state], 0);
    run.go(YARD, OUT_HEX);
    assert_eq!(run.grid(), OUT_HEX + 2, "open on the yard's side");
    run.go(CELLAR, IN_HEX);
    assert_eq!(run.grid(), IN_HEX + 2, "and in the cellar");
}

/// Whom a script moves into the cellar gets out of it, unless a script opens
/// the door later.
#[test]
fn a_player_moved_behind_the_door_is_not_shut_in() {
    let built = build(Some("player.MoveTo LpSpot"));
    assert!(!built.module.lock_pairs.contains_key(&key(R_IN)));
    assert!(!built.module.gates.contains_key(&key(R_IN)));
    assert!(built.module.gates.contains_key(&key(R_OUT)));
    let built = build(Some("player.MoveTo LpSpot\nLpOutRef.Unlock"));
    assert!(built.module.gates.contains_key(&key(R_IN)));
}
