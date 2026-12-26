//! Scripted activations of objects (`codegen::activation`) on the
//! testkit's hall (`testkit::doors`), lowered and run in the engine's VM
//! with the test host: a door activating itself from its `GameMode` block
//! runs its `OnActivate` for the player (flag 1) or does its default
//! action (flag 0), which for a teleport door puts the player onto its
//! exit grid; another object's `GameMode` activating the door leaves it in
//! the door's mailbox, which the door's next tick reads; a teleport door
//! with no script takes the player through at once, on its own map only.

mod support;

use std::sync::OnceLock;

use support::{DUDE, Instance, Obj, World};
use transpile::ir::{BaseFiles, HexAt, Module, SimConfig, SimId, SimKind, WalkMask};
use transpile::lower_layer;
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::testkit::doors::{self, MAP_NUMBER, forms::*, hexes, key};

fn facts() -> LowerFacts {
    let mut facts = LowerFacts::of_slice(&doors::slice());
    for object in &mut facts.placement.objects {
        let base = object.base.as_ref().map(support::local_id).unwrap_or(0);
        object.pid = Some(0x0200_0000 + base);
    }
    facts
        .base_scripts
        .insert(key(GATE), SimId::of(SimKind::Script, &key(GATE_SCRIPT)));
    facts
        .base_scripts
        .insert(key(SWITCH), SimId::of(SimKind::Script, &key(SWITCH_SCRIPT)));
    facts
        .base_scripts
        .insert(key(PLANT), SimId::of(SimKind::Script, &key(PLANT_SCRIPT)));
    facts
        .base_scripts
        .insert(key(VAULT), SimId::of(SimKind::Script, &key(VAULT_SCRIPT)));
    facts
        .base_scripts
        .insert(key(HALL), SimId::of(SimKind::Script, &key(HALL_SCRIPT)));
    facts
        .base_scripts
        .insert(key(POD), SimId::of(SimKind::Script, &key(POD_SCRIPT)));
    facts
}

struct Hall {
    module: Module,
    out: LowerOutput,
}

fn hall() -> &'static Hall {
    static HALL: OnceLock<Hall> = OnceLock::new();
    HALL.get_or_init(|| {
        let module = doors::module();
        let out = lower_layer(
            &module,
            &facts(),
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the hall lowers");
        Hall { module, out }
    })
}

fn program(owner: u32) -> &'static ProgramPlan {
    hall()
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.owner == key(owner).to_string())
        .unwrap_or_else(|| {
            let all: Vec<_> = hall()
                .out
                .plan
                .programs
                .iter()
                .map(|p| (&p.kind, &p.owner))
                .collect();
            panic!("no program for {owner:#x}: {all:?}")
        })
}

fn bytes(plan: &ProgramPlan) -> &'static [u8] {
    &hall().out.lowered.files[&format!("scripts/{}.int", plan.stem)]
}

/// The index of a global by the end of its name.
fn global(suffix: &str) -> usize {
    hall()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.name.ends_with(suffix))
        .unwrap_or_else(|| panic!("no global *{suffix}"))
}

/// The index of the gate's activation mailbox.
fn mailbox() -> usize {
    mailbox_of(R_GATE)
}

fn mailbox_of(door: u32) -> usize {
    let id = transpile::actor_state::av_global(&key(door), transpile::actor_state::ACTIVATION_AV);
    hall()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == id)
        .unwrap_or_else(|| panic!("{door:#x} has no activation mailbox"))
}

const GATE_OBJ: u32 = 101;
const HATCH_OBJ: u32 = 102;
const SWITCH_OBJ: u32 = 103;
const GATE_GRID_OBJ: u32 = 201;
const HATCH_GRID_OBJ: u32 = 202;
const EXIT_GRID_PID: i32 = 0x0500_0010;
const START: i32 = 15_000;

/// The hall running: the gate's and the switch's programs, each with its
/// own instance locals (swapped around each call).
struct Run {
    world: World,
    gate: Instance,
    gate_locals: Vec<i32>,
    switch: Instance,
    switch_locals: Vec<i32>,
    hatch: Instance,
    hatch_locals: Vec<i32>,
}

impl Run {
    fn new() -> Self {
        let gate_plan = program(GATE);
        let switch_plan = program(SWITCH);
        let mut world = World::new(hall().module.globals.len(), gate_plan.local_vars as usize);
        world.map_index = MAP_NUMBER as i32;
        world.objects.get_mut(&DUDE).expect("the player").hex = START;
        // Every slot's object, as the map script exports them.
        for (k, form) in hall().module.refs.keys().enumerate() {
            let object = support::local_id(form) as i32;
            world
                .exports
                .insert(format!("r{}", k + 1).into_bytes(), object);
        }
        for (id, hex) in [
            (GATE_OBJ, hexes::GATE),
            (HATCH_OBJ, hexes::HATCH),
            (SWITCH_OBJ, hexes::SWITCH),
            (GATE_GRID_OBJ, hexes::GATE_GRID),
            (HATCH_GRID_OBJ, hexes::HATCH_GRID),
        ] {
            world.objects.insert(
                id,
                Obj {
                    hex: hex as i32,
                    pid: if id > 200 { EXIT_GRID_PID } else { 0 },
                    ..Obj::default()
                },
            );
        }
        world.self_obj = GATE_OBJ;
        let gate = Instance::load("gate", bytes(gate_plan), &mut world);
        let gate_locals = std::mem::take(&mut world.locals);
        world.locals = vec![0; switch_plan.local_vars as usize];
        world.self_obj = SWITCH_OBJ;
        let switch = Instance::load("switch", bytes(switch_plan), &mut world);
        let switch_locals = std::mem::take(&mut world.locals);
        let hatch_plan = program(HATCH);
        world.locals = vec![0; hatch_plan.local_vars as usize];
        world.self_obj = HATCH_OBJ;
        let hatch = Instance::load("hatch", bytes(hatch_plan), &mut world);
        let hatch_locals = std::mem::take(&mut world.locals);
        Self {
            world,
            gate,
            gate_locals,
            switch,
            switch_locals,
            hatch,
            hatch_locals,
        }
    }

    /// One procedure of the hatch, for `source`; whether it stopped what
    /// the engine does.
    fn hatch(&mut self, procedure: &str, source: u32) -> bool {
        self.world.locals = std::mem::take(&mut self.hatch_locals);
        self.world.self_obj = HATCH_OBJ;
        self.world.source_obj = source;
        self.world.fixed = 1;
        self.world.transcript.clear();
        self.hatch.call(&mut self.world, procedure);
        self.hatch_locals = std::mem::take(&mut self.world.locals);
        self.world.transcript.contains(&support::Event::Overrides)
    }

    /// Where the gate's and the hatch's exit grids are.
    fn grids(&self) -> (i32, i32) {
        (
            self.world.objects[&GATE_GRID_OBJ].hex,
            self.world.objects[&HATCH_GRID_OBJ].hex,
        )
    }

    /// One timer tick of the gate (`fixed_param` 1).
    fn gate_tick(&mut self) {
        self.world.locals = std::mem::take(&mut self.gate_locals);
        self.world.self_obj = GATE_OBJ;
        self.world.fixed = 1;
        self.gate.call(&mut self.world, "timed_event_p_proc");
        self.gate_locals = std::mem::take(&mut self.world.locals);
    }

    fn switch_tick(&mut self) {
        self.world.locals = std::mem::take(&mut self.switch_locals);
        self.world.self_obj = SWITCH_OBJ;
        self.world.fixed = 1;
        self.switch.call(&mut self.world, "timed_event_p_proc");
        self.switch_locals = std::mem::take(&mut self.world.locals);
    }

    fn player_hex(&self) -> i32 {
        self.world.objects[&DUDE].hex
    }

    fn reset(&mut self) {
        self.world.objects.get_mut(&DUDE).expect("the player").hex = START;
    }

    fn set(&mut self, suffix: &str, value: i32) {
        self.world.globals[global(suffix)] = value;
    }

    fn get(&self, suffix: &str) -> i32 {
        self.world.globals[global(suffix)]
    }
}

fn gate_park() -> i32 {
    hall().module.gates[&key(R_GATE)].park as i32
}

#[test]
fn the_build_records_the_doors_and_the_gates_mailbox() {
    let module = &hall().module;
    let grid = |hex| vec![HexAt { elevation: 0, hex }];
    assert_eq!(
        module.door_exits.get(&key(R_GATE)),
        Some(&grid(hexes::GATE_GRID))
    );
    assert_eq!(
        module.door_exits.get(&key(R_HATCH)),
        Some(&grid(hexes::HATCH_GRID))
    );
    mailbox();
    let hatch =
        transpile::actor_state::av_global(&key(R_HATCH), transpile::actor_state::ACTIVATION_AV);
    assert!(
        !module.globals.contains_key(&hatch),
        "a door with no OnActivate block needs no mailbox"
    );
    let gate = program(GATE);
    let program = support::assert_program_ok("gate", bytes(gate));
    for name in ["act_p", "timed_event_p_proc", "use_p_proc"] {
        assert!(
            program.find_procedure(name.as_bytes(), true).is_some(),
            "the gate has {name}"
        );
    }
}

#[test]
fn a_door_activating_itself_runs_its_blocks_or_its_default_action() {
    let mut run = Run::new();
    // Flag 1: its OnActivate runs with the player as the action reference;
    // its `Activate` there takes the player through.
    run.set("TDKNOCK", 1);
    run.gate_tick();
    assert_eq!(run.get("TDKNOCK"), 0);
    assert_eq!(run.get("TDUSES"), 1, "the blocks ran for the player");
    assert_eq!(
        run.player_hex(),
        gate_park(),
        "through the gate, whose grid is away for good"
    );
    // Held: the blocks run, no default action.
    run.reset();
    run.set("TDHOLD", 1);
    run.set("TDKNOCK", 1);
    run.gate_tick();
    assert_eq!(run.get("TDUSES"), 2);
    assert_eq!(run.player_hex(), START, "held: the player stays");
    // Flag 0: the default action alone, with no block run.
    run.set("TDKNOCK", 2);
    run.gate_tick();
    assert_eq!(run.get("TDUSES"), 2, "no block ran");
    assert_eq!(
        run.player_hex(),
        gate_park(),
        "through the gate, whose grid is away for good"
    );
    // Nothing to do: nothing happens.
    run.reset();
    run.gate_tick();
    assert_eq!(run.player_hex(), START);
}

#[test]
fn another_objects_activation_waits_in_the_doors_mailbox() {
    let mut run = Run::new();
    run.set("TDGO", 1);
    run.switch_tick();
    assert_eq!(run.get("TDGO"), 0);
    assert_eq!(
        run.world.globals[mailbox()],
        1,
        "the player's activation left in the gate's mailbox"
    );
    assert_eq!(run.player_hex(), START, "nothing yet");
    run.gate_tick();
    assert_eq!(run.world.globals[mailbox()], 0, "read and cleared");
    assert_eq!(run.get("TDUSES"), 1, "the gate's blocks ran for the player");
    assert_eq!(
        run.player_hex(),
        gate_park(),
        "through the gate, whose grid is away for good"
    );
    // Read once.
    run.reset();
    run.gate_tick();
    assert_eq!(run.get("TDUSES"), 1);
    assert_eq!(run.player_hex(), START);
    // Off the gate's map the mailbox waits.
    run.set("TDGO", 1);
    run.switch_tick();
    run.world.map_index = MAP_NUMBER as i32 + 1;
    run.gate_tick();
    assert_eq!(run.world.globals[mailbox()], 1, "not read off its map");
    run.world.map_index = MAP_NUMBER as i32;
    run.gate_tick();
    assert_eq!(run.world.globals[mailbox()], 0);
    assert_eq!(run.get("TDUSES"), 2);
}

/// The load door of `base` at `hex`: `go` for the switch, then one turn of the
/// door. The times it counted and the player's hex.
fn door_turn(base: u32, go: i32, hex: u32) -> (i32, i32) {
    const DOOR_OBJ: u32 = 104;
    let mut run = Run::new();
    let object = Obj {
        hex: hex as i32,
        ..Obj::default()
    };
    run.world.objects.insert(DOOR_OBJ, object);
    run.set("TDGO", go);
    run.switch_tick();
    let plan = program(base);
    run.world.self_obj = DOOR_OBJ;
    run.world.locals = vec![0; plan.local_vars as usize];
    let mut door = Instance::load("door", bytes(plan), &mut run.world);
    run.world.fixed = 1;
    door.call(&mut run.world, "timed_event_p_proc");
    (run.get("TDUSES"), run.player_hex())
}

#[test]
fn a_door_that_refuses_the_player_takes_him_through_for_a_script() {
    let through = hall().module.gates[&key(R_VAULT)].park as i32;
    // `X.Activate player`: its blocks, which refuse him, do not run.
    assert_eq!(door_turn(VAULT, 6, hexes::VAULT), (0, through));
    // For anybody else they do, and he stays where he is.
    assert_eq!(door_turn(VAULT, 7, hexes::VAULT), (1000, START));
}

#[test]
fn a_door_only_a_variable_names_takes_the_player_through() {
    let through = hall().module.gates[&key(R_VAULT_2)].park as i32;
    assert_eq!(door_turn(VAULT, 8, hexes::VAULT_2), (0, through));
    // The activation of the first vault is not the second's.
    assert_eq!(door_turn(VAULT, 6, hexes::VAULT_2), (0, START));
}

/// Which vaults the pod that stands at `hex` on `elevation` activates for
/// the player.
fn pod(hex: u32, elevation: i32) -> (bool, bool) {
    const POD_OBJ: u32 = 105;
    let mut run = Run::new();
    let object = Obj {
        hex: hex as i32,
        elevation,
        ..Obj::default()
    };
    run.world.objects.insert(POD_OBJ, object);
    // The vaults, so that what a link names can be found.
    for (id, hex) in [(104, hexes::VAULT), (106, hexes::VAULT_2)] {
        run.world.self_obj = id;
        let object = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        run.world.objects.insert(id, object);
        let plan = program(VAULT);
        run.world.locals = vec![0; plan.local_vars as usize];
        let mut vault = Instance::load("vault", bytes(plan), &mut run.world);
        vault.call(&mut run.world, "map_enter_p_proc");
    }
    run.set("TDGO", 9);
    let plan = program(POD);
    run.world.self_obj = POD_OBJ;
    run.world.locals = vec![0; plan.local_vars as usize];
    let mut pod = Instance::load("pod", bytes(plan), &mut run.world);
    run.world.fixed = 1;
    pod.call(&mut run.world, "timed_event_p_proc");
    assert_eq!(run.get("TDGO"), 0, "the pod ran");
    let asked = |door| run.world.globals[mailbox_of(door)] != 0;
    (asked(R_VAULT), asked(R_VAULT_2))
}

#[test]
fn things_of_one_base_ask_for_their_own_links() {
    assert_eq!(pod(hexes::POD, 0), (true, false));
    assert_eq!(pod(hexes::POD_2, 0), (false, true));
    // The same hex on another elevation is another thing.
    assert_eq!(pod(hexes::POD, 1), (false, true));
}

#[test]
fn a_thing_that_cannot_be_told_apart_has_no_link() {
    let none = (false, false);
    assert_eq!(pod(hexes::POD_SHARED, 0), none, "two on one hex");
    assert_eq!(pod(hexes::POD_UNLINKED, 0), none, "it has none");
    assert_eq!(pod(hexes::POD + 40, 0), none, "moved off its hex");
    assert_eq!(pod(hexes::POD_2, 1), none, "moved to another floor");
}

/// A door that puts the player off and is then activated by a variable, with
/// no actor named: the door itself is the actor, and he goes through. Taken
/// for him, it would put him off again and again.
#[test]
fn a_door_activated_for_nobody_is_activated_for_itself() {
    let (uses, at) = door_turn(HALL, 10, hexes::HALL);
    assert_eq!(uses, 1000, "its blocks ran for itself, once");
    assert_eq!(at, hall().module.gates[&key(R_HALL)].park as i32);
}

/// The player's hand on the hall door `door` at `hex`, a turn of the quests'
/// program and one of the door: what the quest saw in the variable the door
/// stored itself in, the times the door counted, the player's hex.
fn put_off(door: u32, hex: u32) -> (i32, i32, i32) {
    let mut run = Run::new();
    // The quest runs from the start of the game.
    let globals = hall().module.globals_in_allocation_order();
    for (value, global) in run.world.globals.iter_mut().zip(globals) {
        *value = global.initial;
    }
    for (id, hex) in [(R_HALL, hexes::HALL), (R_HALL_2, hexes::HALL_2)] {
        let object = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        run.world.objects.insert(id, object);
    }
    run.world.objects.get_mut(&DUDE).expect("the player").hex = hex as i32;
    let plan = program(HALL);
    let door_locals = vec![0; plan.local_vars as usize];
    run.world.locals.clone_from(&door_locals);
    run.world.self_obj = door;
    run.world.source_obj = DUDE;
    let mut own = Instance::load("door", bytes(plan), &mut run.world);
    own.call(&mut run.world, "use_p_proc");
    let locals = std::mem::take(&mut run.world.locals);
    // Another program, with no object of its own.
    let quests = &hall().out.lowered.files["scripts/mfquest.int"];
    run.world.self_obj = 0;
    let mut quests = Instance::load("mfquest", quests, &mut run.world);
    quests.call(&mut run.world, "start");
    run.world.game_time += 60; // its next poll
    quests.call(&mut run.world, "start");
    run.world.self_obj = door;
    run.world.locals = locals;
    run.world.fixed = 1;
    own.call(&mut run.world, "timed_event_p_proc");
    (run.get("TDKNOCK"), run.get("TDUSES"), run.player_hex())
}

/// `set TDKeeper.rKept to GetSelf` by the door, `rKept` read by the quest:
/// equal to the reference by name and to the door's own `GetSelf`, something,
/// equal through copies on both sides, and somewhere (`GetDistance`). The
/// quest's `rMine.Activate` reaches this door, no other.
#[test]
fn what_stored_itself_in_a_quests_variable_is_found_from_there() {
    let park = |door| hall().module.gates[&key(door)].park as i32;
    let first = put_off(R_HALL, hexes::HALL);
    assert_eq!(first, (1 + 4 + 8 + 16 + 32, 1100, park(R_HALL)));
    let second = put_off(R_HALL_2, hexes::HALL_2);
    assert_eq!(second, (2 + 4 + 8 + 16 + 32, 1100, park(R_HALL_2)));
}

/// `set rOld to TDKeeper.rKept` in the script of those that store themselves
/// there: each finds the one before it, of its own kind or itself, not the
/// running one.
#[test]
fn who_stored_itself_is_known_to_the_next_of_its_kind() {
    let mut run = Run::new();
    let plan = program(HALL);
    let mut found = Vec::new();
    for (id, hex) in [(R_HALL, hexes::HALL), (R_HALL_2, hexes::HALL_2)] {
        let object = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        run.world.objects.insert(id, object);
    }
    for (door, hex) in [
        (R_HALL, hexes::HALL),
        (R_HALL_2, hexes::HALL_2),
        (R_HALL_2, hexes::HALL_2),
    ] {
        run.world.objects.get_mut(&DUDE).expect("the player").hex = hex as i32;
        run.world.locals = vec![0; plan.local_vars as usize];
        run.world.self_obj = door;
        run.world.source_obj = DUDE;
        let mut own = Instance::load("door", bytes(plan), &mut run.world);
        own.call(&mut run.world, "use_p_proc");
        found.push(run.get("TDKEEPER_NOLD"));
    }
    assert_eq!(found, [0, 1, 2]);
}

#[test]
fn a_door_with_no_script_takes_the_player_through_on_its_own_map() {
    let mut run = Run::new();
    run.set("TDGO", 2);
    run.switch_tick();
    assert_eq!(
        run.player_hex(),
        hexes::HATCH_GRID as i32,
        "through the hatch"
    );
    assert!(
        run.world.used.is_empty(),
        "no use_obj: the switch is no actor of the door"
    );
    run.reset();
    run.world.map_index = MAP_NUMBER as i32 + 1;
    run.set("TDGO", 2);
    run.switch_tick();
    assert_eq!(run.player_hex(), START, "not on the hatch's map");
}

#[test]
fn a_door_set_destroyed_holds_the_player_until_it_is_whole_again() {
    let mut run = Run::new();
    // The gate has a script: its grid is away for good (14.124).
    let home = (gate_park(), hexes::HATCH_GRID as i32);
    // Whole: its program leaves everything where it is.
    assert!(!run.hatch("use_p_proc", DUDE));
    run.hatch("map_enter_p_proc", 0);
    run.gate_tick();
    assert_eq!(run.grids(), home);
    // Destroyed while it stands open: shut, and its grid is out of reach.
    run.world.objects.get_mut(&HATCH_OBJ).expect("it").open = true;
    run.set("TDGO", 3);
    run.switch_tick();
    // At once: in a fight no timer of the doors comes.
    let gates = &hall().module.gates;
    let parks = (gates[&key(R_GATE)].park, gates[&key(R_HATCH)].park);
    assert_eq!(run.grids(), (parks.0 as i32, parks.1 as i32));
    run.hatch("timed_event_p_proc", 0);
    run.gate_tick();
    assert!(!run.world.objects[&HATCH_OBJ].open);
    let away = run.grids();
    assert_eq!(away, (parks.0 as i32, parks.1 as i32));
    assert_ne!(away.0, away.1, "each has a hex of its own");
    run.set("TDGO", 5);
    run.switch_tick();
    assert_eq!(run.get("TDUSES"), 12, "GetDestroyed of both");
    // The player's hand is refused, another's is not.
    assert!(run.hatch("use_p_proc", DUDE));
    assert!(!run.hatch("use_p_proc", SWITCH_OBJ));
    // It stays so, at the next look and the next entry.
    run.hatch("timed_event_p_proc", 0);
    run.hatch("map_enter_p_proc", 0);
    assert_eq!(run.grids(), away);
    // A script that takes the player through finds the grid in its place.
    run.set("TDGO", 2);
    run.switch_tick();
    assert_eq!(run.player_hex(), home.1);
    assert_eq!(run.grids(), (away.0, home.1));
    run.reset();
    run.hatch("map_enter_p_proc", 0);
    assert_eq!(run.grids(), away);
    // Whole again: back in front of the door.
    run.set("TDGO", 4);
    run.switch_tick();
    assert_eq!(run.grids(), home);
    run.hatch("timed_event_p_proc", 0);
    run.gate_tick();
    assert_eq!(run.grids(), home);
    assert!(!run.hatch("use_p_proc", DUDE));
}

#[test]
fn a_picked_plant_keeps_it_in_itself() {
    let module = &hall().module;
    for plant in [R_PLANT, R_PLANT_2] {
        assert_eq!(module.destroyed.get(&key(plant)), Some(&false));
        let state =
            transpile::actor_state::av_global(&key(plant), transpile::actor_state::DESTROYED_AV);
        assert!(!module.globals.contains_key(&state), "no global");
    }
    let plan = program(PLANT);
    let mut run = Run::new();
    let mut plants = [Vec::new(), Vec::new()];
    let mut instances = Vec::new();
    for (i, hex) in [(0, hexes::PLANT), (1, hexes::PLANT_2)] {
        let object = 301 + i as u32;
        let at = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        run.world.objects.insert(object, at);
        run.world.self_obj = object;
        run.world.locals = vec![0; plan.local_vars as usize];
        instances.push(Instance::load("plant", bytes(plan), &mut run.world));
        plants[i] = std::mem::take(&mut run.world.locals);
    }
    let mut pick = |run: &mut Run, i: usize| {
        run.world.locals = std::mem::take(&mut plants[i]);
        run.world.self_obj = 301 + i as u32;
        run.world.source_obj = DUDE;
        run.world.transcript.clear();
        instances[i].call(&mut run.world, "use_p_proc");
        plants[i] = std::mem::take(&mut run.world.locals);
        (
            run.get("TDUSES"),
            run.world.transcript.contains(&support::Event::Overrides),
        )
    };
    assert_eq!(pick(&mut run, 0).0, 1);
    assert_eq!(pick(&mut run, 0), (1, true), "nothing the second time");
    assert_eq!(pick(&mut run, 1).0, 2, "the other plant is whole");
    assert_eq!(pick(&mut run, 0).0, 2);
}

/// The hall's own map without a hex out of reach: named, not guessed.
#[test]
fn a_map_with_no_hex_out_of_reach_fails_by_name() {
    for hexes in [Some((0..40_000).collect::<Vec<u32>>()), None] {
        let error = doors::try_module(|slice| {
            slice.walkable.clear();
            if let Some(hexes) = hexes {
                let mask = WalkMask {
                    elevation: 0,
                    hexes,
                };
                slice.walkable.insert(doors::MAP.into(), vec![mask]);
            }
        })
        .expect_err("no place for the grids");
        let text = error.to_string();
        assert!(
            text.contains("000c01") && text.contains(doors::MAP),
            "{text}"
        );
    }
}
