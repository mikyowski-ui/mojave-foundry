//! Doors only a script opens hold the player like a locked one
//! (`transpile::gates`, contracts 14.77): a passage whose script refuses his
//! hand, and a hatch that lies over a stair. Everything is invented; no game
//! data.

mod support;

use support::{DUDE, Instance, Obj, World};
use transpile::actor_state::{DOOR_AV, av_global};
use transpile::ir::{
    BaseFiles, FormKey, HexAt, Module, PlacedKind, PlacedObject, Placement, SimConfig, SimId,
    SimKind, SimSlice, WalkMask,
};
use transpile::lowered::{LowerFacts, LowerOutput};
use transpile::source::{SimSource, SourceBase, SourceBody, SourceName, SourceRef, SourceScript};

const PLUGIN: &str = "loft.esm";
const DOOR: u32 = 0x110;
const SCRIPT: u32 = 0x120;
const SWITCH: u32 = 0x130;
const OPENER: u32 = 0x140;
const R_DOOR: u32 = 0x201;
const R_SWITCH: u32 = 0x202;
const R_LIKE: u32 = 0x203;
const DOOR_PID: u32 = 0x0200_0110;
const LIKE_PID: u32 = 0x0200_0111;
const SWITCH_PID: u32 = 0x0200_0130;
const GRID_PID: i32 = 0x0500_0010;
const HEX: u32 = 20_100;
const O_DOOR: u32 = 304;
const O_GRIDS: [u32; 2] = [305, 306];
const O_LIKE: u32 = 307;
const GRIDS: [HexAt; 2] = [
    HexAt {
        elevation: 1,
        hex: HEX + 2,
    },
    HexAt {
        elevation: 0,
        hex: HEX + 4,
    },
];

const REMOTE: &str = "scn LoRemote\nref who\nbegin OnActivate\nset who to GetActionRef\n\
    if IsActionRef player == 1\nShowMessage LoNo\nelseif who.IsActor == 1\nelse\nActivate\n\
    endif\nend\n";

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn body(text: &str) -> SourceBody {
    SourceBody {
        source: text.to_owned(),
        vars: Vec::new(),
        references: Vec::new(),
    }
}

struct Built {
    module: Module,
    out: LowerOutput,
}

/// The door on elevation 1 with `script`; `stair`: it lies over a stair with
/// a grid on each elevation, else it leads to another map by the first grid.
fn build(script: &str, stair: bool) -> Built {
    build_with(script, stair, "LoDoorRef.SetOpenState 1", false)
}

/// As [`build`], with the switch's statement, and the door hidden at the
/// start.
fn build_with(script: &str, stair: bool, opener: &str, hidden: bool) -> Built {
    build_pair(script, stair, opener, hidden, false)
}

/// As [`build_with`]; `like`: a second door of the same base stands on the
/// same hex, hidden at the start, with a PID and an exit grid of its own.
fn build_pair(script: &str, stair: bool, opener: &str, hidden: bool, like: bool) -> Built {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    for (id, sig, name) in [
        (DOOR, "DOOR", "LoDoor"),
        (SCRIPT, "SCPT", "LoRemote"),
        (SWITCH, "ACTI", "LoSwitch"),
        (OPENER, "SCPT", "LoOpener"),
        (R_SWITCH, "REFR", "LoSwitchRef"),
        (R_DOOR, "REFR", "LoDoorRef"),
        (R_LIKE, "REFR", "LoLikeRef"),
    ] {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    let mut refs = vec![(R_DOOR, DOOR), (R_SWITCH, SWITCH)];
    refs.extend(like.then_some((R_LIKE, DOOR)));
    for (reference, base) in refs {
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: None,
                base: Some(key(base)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: hidden && reference == R_DOOR || reference == R_LIKE,
                persistent: true,
                lock: None,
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
            script: Some(key(SCRIPT)),
        },
    );
    s.base_scripts.insert(key(DOOR), key(SCRIPT));
    s.scripts.insert(
        key(SCRIPT),
        SourceScript {
            editor_id: Some("LoRemote".to_owned()),
            script_type: 0,
            body: body(script),
        },
    );
    s.bases.insert(
        key(SWITCH),
        SourceBase {
            sig: "ACTI".to_owned(),
            editor_id: None,
            script: Some(key(OPENER)),
        },
    );
    s.base_scripts.insert(key(SWITCH), key(OPENER));
    s.scripts.insert(
        key(OPENER),
        SourceScript {
            editor_id: Some("LoOpener".to_owned()),
            script_type: 0,
            body: body(&format!("scn LoOpener\nbegin OnActivate\n{opener}\nend\n")),
        },
    );
    let mut objects = vec![
        PlacedObject {
            map: "loft".to_owned(),
            map_number: 1,
            elevation: 1,
            hex: HEX,
            kind: PlacedKind::Door,
            object_id: Some(4),
            pid: Some(DOOR_PID),
            hidden,
            reference: Some(key(R_DOOR)),
            base: Some(key(DOOR)),
            ..PlacedObject::default()
        },
        PlacedObject {
            map: "loft".to_owned(),
            map_number: 1,
            elevation: 1,
            hex: HEX + 40,
            kind: PlacedKind::Scenery,
            object_id: Some(5),
            pid: Some(SWITCH_PID),
            reference: Some(key(R_SWITCH)),
            base: Some(key(SWITCH)),
            ..PlacedObject::default()
        },
    ];
    if like {
        objects.push(PlacedObject {
            object_id: Some(6),
            pid: Some(LIKE_PID),
            hidden: true,
            reference: Some(key(R_LIKE)),
            ..objects[0].clone()
        });
    }
    let mut placement = Placement::new(objects);
    placement.sort();
    let mut slice = SimSlice {
        name: "loft".to_owned(),
        placement,
        ..SimSlice::default()
    };
    let grids: Vec<_> = GRIDS.iter().map(|at| (key(R_DOOR), *at)).collect();
    if stair {
        slice.door_stairs.insert("loft".to_owned(), grids);
    } else {
        slice
            .door_grids
            .insert("loft".to_owned(), grids[..1].to_vec());
        if like {
            let at = HexAt {
                elevation: 1,
                hex: HEX - 2,
            };
            let own = slice.door_grids.get_mut("loft").expect("the grids");
            own.push((key(R_LIKE), at));
        }
    }
    slice.walkable.insert(
        "loft".to_owned(),
        vec![
            WalkMask {
                elevation: 0,
                hexes: (0..10_000).collect(),
            },
            WalkMask {
                elevation: 1,
                hexes: (14_000..22_000).collect(),
            },
        ],
    );
    let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(&slice);
    for (base, script) in [(DOOR, SCRIPT), (SWITCH, OPENER)] {
        facts
            .base_scripts
            .insert(key(base), SimId::of(SimKind::Script, &key(script)));
    }
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    Built { module, out }
}

fn load(built: &Built, owner: u32, world: &mut World) -> Instance {
    let programs = &built.out.plan.programs;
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
    let bytes = &built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    Instance::load("one", bytes, world)
}

/// The map with the door and its grids, and the door's program after entry.
fn enter(built: &Built) -> (World, Instance) {
    let all = built.module.globals_in_allocation_order();
    let mut world = World::new(all.len() + 8, 64);
    for (i, g) in all.iter().enumerate() {
        world.globals[i] = g.initial;
    }
    world.map_index = 1;
    world.objects.insert(
        O_DOOR,
        Obj {
            pid: DOOR_PID as i32,
            hex: HEX as i32,
            elevation: 1,
            ..Obj::default()
        },
    );
    for (id, at) in O_GRIDS.iter().zip(GRIDS) {
        world.objects.insert(
            *id,
            Obj {
                pid: GRID_PID,
                hex: at.hex as i32,
                elevation: i32::from(at.elevation),
                ..Obj::default()
            },
        );
    }
    // The map's program holds the slots of what other programs name.
    for plan in built.out.plan.programs.iter().filter(|p| p.kind == "map") {
        let bytes = &built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        Instance::load("map", bytes, &mut world);
    }
    world.self_obj = O_DOOR;
    world.source_obj = DUDE;
    let mut program = load(built, DOOR, &mut world);
    program.call(&mut world, "map_enter_p_proc");
    (world, program)
}

fn at_home(world: &World) -> [bool; 2] {
    [0, 1].map(|i| {
        let grid = &world.objects[&O_GRIDS[i]];
        grid.hex as u32 == GRIDS[i].hex && grid.elevation == i32::from(GRIDS[i].elevation)
    })
}

/// A hatch holds the player on both floors until its state is open, and is
/// not opened by his hand.
#[test]
fn a_hatch_over_a_stair_holds_until_a_script_opens_it() {
    let built = build(REMOTE, true);
    let gate = &built.module.gates[&key(R_DOOR)];
    assert!(gate.by_state && !gate.always && !gate.by_lock);
    assert_eq!(gate.grids.len(), 2);
    // On no floor's ground.
    assert!(!(0..10_000).contains(&gate.park) && !(14_000..22_000).contains(&gate.park));
    let (mut world, mut door) = enter(&built);
    assert_eq!(at_home(&world), [false, false]);
    door.call(&mut world, "use_p_proc");
    assert_eq!(at_home(&world), [false, false], "not by hand");
    let id = av_global(&key(R_DOOR), DOOR_AV);
    let all = built.module.globals_in_allocation_order();
    let state = all.iter().position(|g| g.id == id).expect("kept");
    let mut switch = load(&built, SWITCH, &mut world);
    switch.call(&mut world, "use_p_proc");
    assert_eq!(world.globals[state], 1);
    assert_eq!(at_home(&world), [true, true], "at once");
    world.self_obj = O_DOOR;
    door.call(&mut world, "map_enter_p_proc");
    assert_eq!(at_home(&world), [true, true]);
    world.globals[state] = 3;
    door.call(&mut world, "map_enter_p_proc");
    assert_eq!(at_home(&world), [false, false], "shut again");
}

/// A passage whose script never lets the player through holds him always.
#[test]
fn a_passage_that_refuses_the_hand_holds() {
    let built = build(REMOTE, false);
    assert!(built.module.gates[&key(R_DOOR)].always);
    let (mut world, mut door) = enter(&built);
    assert!(!at_home(&world)[0]);
    door.call(&mut world, "use_p_proc");
    assert!(!at_home(&world)[0]);
}

/// Where the script lets the player through, or does under a condition
/// nobody knows beforehand, it does not hold him always. With `OnActivate`
/// blocks his step asks them (`a_step_is_the_hand_on_the_door`).
#[test]
fn a_script_that_may_open_leaves_the_way() {
    for (text, holds) in [
        ("begin OnActivate\nActivate\nend\n", false),
        (
            "begin OnActivate\nif LoSwitchRef.GetDisabled\nActivate\nelse\nShowMessage LoNo\nendif\nend\n",
            false,
        ),
        (
            "begin OnActivate\nif IsActionRef player == 0\nActivate\nendif\nend\n",
            true,
        ),
        (
            "ref who\nbegin OnActivate\nset who to GetActionRef\nif who != player\nActivate\nendif\nend\n",
            true,
        ),
        (
            "begin OnActivate\nif IsActionRef player\nreturn\nendif\nActivate\nend\n",
            true,
        ),
        ("begin GameMode\nLoSwitchRef.Disable\nend\n", false),
    ] {
        let built = build(&format!("scn LoRemote\n{text}"), false);
        let gate = built.module.gates.get(&key(R_DOOR));
        assert_eq!(gate.is_some_and(|g| g.always), holds, "{text}");
        assert_eq!(
            gate.is_some_and(|g| g.by_step),
            text.contains("begin OnActivate"),
            "{text}"
        );
    }
}

/// The program of the hexes in front of the door, and its attachment.
fn step_of(built: &Built, world: &mut World) -> Instance {
    let plan = built.out.plan.programs.iter().find(|p| p.kind == "step");
    let plan = plan.expect("a step program");
    let row = plan.row;
    let sites = built.out.plan.maps.iter().flat_map(|m| &m.attachments);
    let sites: Vec<_> = sites.filter(|a| a.script_index == row).collect();
    assert!(
        matches!(&sites[..], [one] if matches!(one.site,
            emit::map::ScriptSite::Spatial { hex, elevation: 1, radius: 1 } if hex == GRIDS[0].hex as i32)),
        "{sites:?}"
    );
    let bytes = &built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    Instance::load("step", bytes, world)
}

/// The player at `hex` of the door's floor: the step program's look, then
/// the door's in the update asked for. The two have locals of their own.
fn walks_to(
    world: &mut World,
    (step, door): (&mut Instance, &mut Instance),
    other: &mut Vec<i32>,
    hex: u32,
) -> u32 {
    let player = world.objects.get_mut(&DUDE).expect("the player");
    (player.hex, player.elevation) = (hex as i32, 1);
    let before = world.map_update_requests;
    world.source_obj = DUDE;
    std::mem::swap(&mut world.locals, other);
    step.call(world, "spatial_p_proc");
    std::mem::swap(&mut world.locals, other);
    if world.map_update_requests > before {
        world.self_obj = O_DOOR;
        door.call(world, "map_update_p_proc");
    }
    world.objects[&DUDE].hex as u32
}

/// The player's click on such a door is the same hand: its `Activate` takes
/// him through at once, a lock is left to the engine, nobody else goes.
#[test]
fn a_click_on_a_door_with_a_script_leads_through() {
    let open = "scn LoRemote\nbegin OnActivate\nActivate\nend\n";
    for (text, who, locked, goes) in [
        (open, DUDE, false, true),
        (open, DUDE, true, false),
        (open, O_DOOR, false, false),
        (REMOTE, DUDE, false, false),
    ] {
        let built = build(text, false);
        let park = built.module.gates[&key(R_DOOR)].park as i32;
        let (mut world, mut door) = enter(&built);
        world.objects.get_mut(&DUDE).expect("the player").hex = HEX as i32 + 1;
        world.objects.get_mut(&O_DOOR).expect("the door").locked = locked;
        world.source_obj = who;
        door.call(&mut world, "use_p_proc");
        assert_eq!(world.objects[&DUDE].hex == park, goes, "{text} {locked}");
    }
}

/// A door with a script of its own (contracts 14.124): its grids are away
/// for good, the step in front of it runs its blocks once, and their
/// `Activate` takes the player through.
#[test]
fn a_step_is_the_hand_on_the_door() {
    let front = GRIDS[0].hex;
    let away = front + 8;
    for (text, opens) in [
        ("scn LoRemote\nbegin OnActivate\nActivate\nend\n", true),
        (REMOTE, false),
    ] {
        let built = build(text, false);
        let park = built.module.gates[&key(R_DOOR)].park;
        assert!(park > 0, "the engine knows no hex 0 for the player");
        let (mut world, mut door) = enter(&built);
        assert_eq!(world.objects[&O_GRIDS[0]].hex as u32, park);
        let mut step = step_of(&built, &mut world);
        let mut locals = vec![0; world.locals.len()];
        let both = (&mut step, &mut door);
        let end = walks_to(&mut world, both, &mut locals, front);
        assert_eq!(end, if opens { park } else { front }, "{text}");
        // He stands there still: nothing asks again.
        let asked = world.map_update_requests;
        assert_eq!(
            walks_to(&mut world, (&mut step, &mut door), &mut locals, front),
            front
        );
        assert_eq!(world.map_update_requests, asked);
        // Off and on again: a new try.
        walks_to(&mut world, (&mut step, &mut door), &mut locals, away);
        let end = walks_to(&mut world, (&mut step, &mut door), &mut locals, front);
        assert_eq!(end, if opens { park } else { front });
        // Set down on it at his arrival: no hand on the door.
        std::mem::swap(&mut world.locals, &mut locals);
        world.objects.get_mut(&DUDE).expect("the player").hex = away as i32;
        step.call(&mut world, "map_enter_p_proc");
        // The load's own update still finds him at the map's entrance.
        step.call(&mut world, "map_update_p_proc");
        world.objects.get_mut(&DUDE).expect("the player").hex = front as i32;
        step.call(&mut world, "map_update_p_proc");
        std::mem::swap(&mut world.locals, &mut locals);
        assert_eq!(
            walks_to(&mut world, (&mut step, &mut door), &mut locals, front),
            front
        );
        // Moved off by a script, without a step: the next update sees it,
        // and the door is not dead to him.
        std::mem::swap(&mut world.locals, &mut locals);
        world.objects.get_mut(&DUDE).expect("the player").hex = away as i32;
        step.call(&mut world, "map_update_p_proc");
        std::mem::swap(&mut world.locals, &mut locals);
        let end = walks_to(&mut world, (&mut step, &mut door), &mut locals, front);
        assert_eq!(end, if opens { park } else { front });
    }
}

/// A door hidden at the start keeps its grids away until a script shows it,
/// at once and in a fight too, and again when one hides it (contracts
/// 14.140). One no script shows never leads through.
#[test]
fn a_door_that_is_not_there_leads_nowhere() {
    let turn = "if LoDoorRef.GetDisabled\nLoDoorRef.Enable\nelse\nLoDoorRef.Disable\nendif";
    let plain = "scn LoRemote\nshort s\nbegin OnLoad\nset s to 1\nend\n";
    for hidden in [true, false] {
        let built = build_with(plain, false, turn, hidden);
        let gate = &built.module.gates[&key(R_DOOR)];
        assert!(gate.by_presence && !gate.always && !gate.by_step);
        let (mut world, mut door) = enter(&built);
        assert_eq!(at_home(&world)[0], !hidden);
        let mut switch = load(&built, SWITCH, &mut world);
        world.combat = true;
        for shown in [hidden, !hidden, hidden] {
            switch.call(&mut world, "use_p_proc");
            assert_eq!(world.objects[&O_DOOR].hidden, !shown);
            assert_eq!(at_home(&world)[0], shown, "at once");
            world.self_obj = O_DOOR;
            door.call(&mut world, "map_enter_p_proc");
            assert_eq!(at_home(&world)[0], shown, "and at the next entry");
        }
    }
    let built = build_with(plain, false, "LoSwitchRef.Disable", true);
    let gate = &built.module.gates[&key(R_DOOR)];
    assert!(gate.always && !gate.by_presence);
    assert!(!at_home(&enter(&built).0)[0]);
    // Always there: nothing to park.
    let built = build_with(plain, false, "LoSwitchRef.Disable", false);
    assert!(!built.module.gates.contains_key(&key(R_DOOR)));
}

/// The step in front of a hidden door with a script of its own is no hand
/// on it.
#[test]
fn nobody_lays_a_hand_on_a_hidden_door() {
    let built = build_with(
        "scn LoRemote\nbegin OnActivate\nActivate\nend\n",
        false,
        "LoDoorRef.Enable",
        true,
    );
    let gate = &built.module.gates[&key(R_DOOR)];
    assert!(gate.by_step && gate.by_presence);
    let park = gate.park;
    let (front, away) = (GRIDS[0].hex, GRIDS[0].hex + 8);
    let (mut world, mut door) = enter(&built);
    let mut step = step_of(&built, &mut world);
    let mut locals = vec![0; world.locals.len()];
    let end = walks_to(&mut world, (&mut step, &mut door), &mut locals, front);
    assert_eq!(end, front);
    walks_to(&mut world, (&mut step, &mut door), &mut locals, away);
    let mut switch = load(&built, SWITCH, &mut world);
    switch.call(&mut world, "use_p_proc");
    let end = walks_to(&mut world, (&mut step, &mut door), &mut locals, front);
    assert_eq!(end, park, "shown, it leads through");
}

/// Two like doors that take turns on one hex, with one program: each takes
/// him through its own exit, by its PID.
#[test]
fn like_doors_on_one_hex_lead_each_its_own_way() {
    let built = build_pair(
        "scn LoRemote\nbegin OnActivate\nActivate\nend\n",
        false,
        "LoDoorRef.Disable\nLoLikeRef.Enable",
        false,
        true,
    );
    let gates = &built.module.gates;
    let parks = [R_DOOR, R_LIKE].map(|door| gates[&key(door)].park as i32);
    assert_ne!(parks[0], parks[1]);
    let (mut world, mut door) = enter(&built);
    let own = world.objects[&O_DOOR].clone();
    let like = Obj {
        pid: LIKE_PID as i32,
        hidden: true,
        ..own
    };
    world.objects.insert(O_LIKE, like);
    // The map's program finds both.
    for plan in built.out.plan.programs.iter().filter(|p| p.kind == "map") {
        let bytes = &built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        Instance::load("map", bytes, &mut world).call(&mut world, "map_enter_p_proc");
    }
    let shown = |world: &World| [O_DOOR, O_LIKE].map(|o| !world.objects[&o].hidden);
    let mut click = |world: &mut World, object: u32| {
        world.objects.get_mut(&DUDE).expect("the player").hex = HEX as i32 + 1;
        (world.self_obj, world.source_obj) = (object, DUDE);
        door.call(world, "use_p_proc");
        world.objects[&DUDE].hex
    };
    assert_eq!(shown(&world), [true, false]);
    assert_eq!(click(&mut world, O_DOOR), parks[0]);
    let mut switch = load(&built, SWITCH, &mut world);
    switch.call(&mut world, "use_p_proc");
    assert_eq!(shown(&world), [false, true]);
    assert_eq!(click(&mut world, O_LIKE), parks[1]);
}
