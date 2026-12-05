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
use transpile::ir::{BaseFiles, HexAt, Module, SimConfig, SimId, SimKind};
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
    let id = transpile::actor_state::av_global(&key(R_GATE), transpile::actor_state::ACTIVATION_AV);
    hall()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == id)
        .expect("the gate has an activation mailbox")
}

const GATE_OBJ: u32 = 101;
const SWITCH_OBJ: u32 = 103;
const START: i32 = 15_000;

/// The hall running: the gate's and the switch's programs, each with its
/// own instance locals (swapped around each call).
struct Run {
    world: World,
    gate: Instance,
    gate_locals: Vec<i32>,
    switch: Instance,
    switch_locals: Vec<i32>,
}

impl Run {
    fn new() -> Self {
        let gate_plan = program(GATE);
        let switch_plan = program(SWITCH);
        let mut world = World::new(hall().module.globals.len(), gate_plan.local_vars as usize);
        world.map_index = MAP_NUMBER as i32;
        world.objects.get_mut(&DUDE).expect("the player").hex = START;
        for (id, hex) in [(GATE_OBJ, hexes::GATE), (SWITCH_OBJ, hexes::SWITCH)] {
            world.objects.insert(
                id,
                Obj {
                    hex: hex as i32,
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
        Self {
            world,
            gate,
            gate_locals,
            switch,
            switch_locals,
        }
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
        hexes::GATE_GRID as i32,
        "through the gate"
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
        hexes::GATE_GRID as i32,
        "through the gate"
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
        hexes::GATE_GRID as i32,
        "through the gate"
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
