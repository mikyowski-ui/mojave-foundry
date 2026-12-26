//! Creatures that are bolted down (contracts 14.122): who is one by the
//! records, that no program of theirs takes a step, and that the hexes
//! around one are shut during its own turn of a fight and at no other time.
//! Synthetic data, run in the VM.

mod rt_support;

use std::collections::BTreeSet;

use rt_support::{Built, DUDE, Instance, World, f, key, object, pid};
use transpile::immobile::{BLOCKER, HIT, HIT_HOOK, TURN, TURN_HOOK, shut_global};
use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, Runner, SimConfig};
use transpile::lowered::ProgramPlan;
use transpile::source::{SourceLocation, SourcePackage, SourceTarget};
use transpile::{build_module, lower_layer};
use vault_formats::geometry::HexGrid;
use vault_vm::RunOutcome;

const START: i32 = 1;
const END: i32 = 0;
const FIGHT_BROKEN_OFF: i32 = -1;
const FIGHT_OVER: i32 = -2;

/// The guard's hex in the harness.
fn guard_hex(world: &World) -> i32 {
    world.objects[&object(f::R_GUARD)].hex
}

/// The world, its guard bolted down when `held`.
fn world(held: bool) -> Built {
    rt_support::build_with("", |s, _| {
        if held {
            s.immobile.insert(key(f::GUARD));
        }
    })
}

/// [`world`] with the guard bolted down and a door on side `side` of him.
fn world_with_door(side: u8) -> Built {
    let (mut source, mut slice) = rt_support::source("");
    source.immobile.insert(key(f::GUARD));
    let hex = slice
        .placement
        .objects
        .iter()
        .find(|o| o.base == Some(key(f::GUARD)))
        .map(|o| o.hex as i32)
        .expect("the guard");
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        hex: HexGrid::step(hex, side, 1).unwrap() as u32,
        kind: PlacedKind::Door,
        object_id: Some(900),
        pid: Some(0x0200_0900),
        ..PlacedObject::default()
    });
    let facts = rt_support::facts(&slice);
    let module = build_module(&source, &slice, &SimConfig::default()).unwrap();
    let out = lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    Built { module, out }
}

fn plan(built: &Built) -> Option<&ProgramPlan> {
    built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "immobile")
}

fn hold(built: &Built, world: &mut World) -> Instance {
    let plan = plan(built).expect("the program that holds them");
    Instance::load(&plan.stem, built.bytes(plan), world)
}

fn turn(world: &mut World, hold: &mut Instance, event: i32, who: u32) {
    world.hook_args = vec![event, who as i32, 0];
    hold.call(world, TURN);
}

/// The hexes with a blocker of the program on them; two on one would show
/// as a different count of objects.
fn shut(world: &World) -> BTreeSet<i32> {
    let found: Vec<i32> = world
        .objects
        .values()
        .filter(|o| o.pid as u32 == BLOCKER)
        .map(|o| o.hex)
        .collect();
    let hexes: BTreeSet<i32> = found.iter().copied().collect();
    assert_eq!(hexes.len(), found.len(), "two on one hex: {found:?}");
    hexes
}

fn around(hex: i32) -> BTreeSet<i32> {
    (0..6)
        .map(|side| HexGrid::step(hex, side, 1).unwrap())
        .collect()
}

#[test]
fn the_hexes_around_one_are_shut_in_its_own_turn_only() {
    let built = world(true);
    let mut world = World::new(&built.module, 0);
    let mut hold = hold(&built, &mut world);
    let guard = object(f::R_GUARD);
    let hex = guard_hex(&world);
    for _ in 0..2 {
        for other in [DUDE, object(f::R_MERCHANT)] {
            turn(&mut world, &mut hold, START, other);
            assert!(shut(&world).is_empty(), "somebody else's turn");
            turn(&mut world, &mut hold, END, other);
        }
        turn(&mut world, &mut hold, START, guard);
        assert_eq!(shut(&world), around(hex));
        turn(&mut world, &mut hold, END, guard);
        assert!(shut(&world).is_empty());
        assert_eq!(world.globals[built.global(&shut_global())], 0);
    }
}

/// Instructions the program runs for one event of a fight.
fn cost(world: &mut World, hold: &mut Instance, proc: &str, args: Vec<i32>) -> usize {
    world.hook_args = args;
    let program = &hold.vm.program;
    let index = program.find_procedure(proc.as_bytes(), true).unwrap();
    hold.vm.prepare_host_call(index, true).unwrap();
    let mut count = 1;
    while hold.vm.run(world, 1).unwrap() == RunOutcome::Budget {
        count += 1;
    }
    count
}

/// The hooks run in every fight, so somebody else's turn must cost next to
/// nothing.
#[test]
fn a_turn_of_somebody_mobile_costs_next_to_nothing() {
    let built = world(true);
    let mut world = World::new(&built.module, 0);
    let mut hold = hold(&built, &mut world);
    let (guard, other) = (object(f::R_GUARD) as i32, object(f::R_MERCHANT) as i32);
    let mut of = |who| {
        [
            cost(&mut world, &mut hold, TURN, vec![START, who, 0]),
            cost(&mut world, &mut hold, TURN, vec![END, who, 0]),
            cost(&mut world, &mut hold, HIT, vec![who, 0, 0, 0, 0]),
        ]
    };
    let (mobile, held) = (of(other), of(guard));
    println!("start, end, hit: mobile {mobile:?}, immobile {held:?}");
    assert!(mobile.iter().all(|n| *n < 100), "{mobile:?}");
    assert!(held.iter().all(|n| *n < 1000), "{held:?}");
}

/// Whatever comes instead of the turn's end opens them.
#[test]
fn no_hex_stays_shut() {
    let built = world(true);
    let g = built.global(&shut_global());
    let guard = object(f::R_GUARD);
    let started = || {
        let mut world = World::new(&built.module, 0);
        let mut hold = hold(&built, &mut world);
        turn(&mut world, &mut hold, START, guard);
        assert_eq!(shut(&world).len(), 6);
        (world, hold)
    };
    // The fight is broken off, or over.
    for event in [FIGHT_BROKEN_OFF, FIGHT_OVER] {
        let (mut world, mut hold) = started();
        turn(&mut world, &mut hold, event, guard);
        assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
    }
    // The next turn begins, another's or its own.
    let (mut world, mut hold) = started();
    turn(&mut world, &mut hold, START, DUDE);
    assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
    let (mut world, mut hold) = started();
    turn(&mut world, &mut hold, START, guard);
    assert_eq!(shut(&world).len(), 6, "six, not twelve");
    // The creature is gone from the map before the end (blown to bits).
    let (mut world, mut hold) = started();
    world.objects.remove(&guard);
    turn(&mut world, &mut hold, END, guard);
    assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
    // It stands elsewhere at the end (a script placed it there).
    let (mut world, mut hold) = started();
    world.objects.get_mut(&guard).unwrap().hex = 9_050;
    turn(&mut world, &mut hold, END, guard);
    assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
    // Saved and loaded in between: the objects and the campaign globals
    // are there, the program is new; the map is entered.
    let (mut world, _) = started();
    let mut fresh = self::hold(&built, &mut world);
    assert_eq!(shut(&world).len(), 6);
    fresh.call(&mut world, "map_enter_p_proc");
    assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
}

/// The map is left in between: what is shut there is opened on coming back,
/// and until then nothing is shut elsewhere and nothing of it forgotten.
#[test]
fn a_map_left_in_a_turn_is_opened_on_coming_back() {
    let built = world(true);
    let g = built.global(&shut_global());
    let guard = object(f::R_GUARD);
    let mut world = World::new(&built.module, 0);
    let mut hold = hold(&built, &mut world);
    turn(&mut world, &mut hold, START, guard);
    let noted = world.globals[g];
    let left = std::mem::take(&mut world.objects);
    world.map_index = 7;
    world.objects.insert(guard, left[&guard].clone());
    hold.call(&mut world, "map_enter_p_proc");
    turn(&mut world, &mut hold, START, guard);
    assert_eq!((shut(&world).len(), world.globals[g]), (0, noted));
    world.map_index = 1;
    world.objects = left;
    hold.call(&mut world, "map_enter_p_proc");
    assert_eq!((shut(&world).len(), world.globals[g]), (0, 0));
}

/// A route takes a door before what else lies on its hex, so the hexes
/// behind a door beside it are shut too; on every side of it.
#[test]
fn behind_a_door_beside_one_it_is_shut_too() {
    for side in 0..6 {
        let built = world_with_door(side);
        let mut world = World::new(&built.module, 0);
        let mut hold = hold(&built, &mut world);
        let guard = object(f::R_GUARD);
        let hex = guard_hex(&world);
        let door = HexGrid::step(hex, side, 1).unwrap();
        turn(&mut world, &mut hold, START, guard);
        let mut want = around(hex);
        want.extend(around(door));
        want.remove(&hex);
        assert_eq!(shut(&world), want, "side {side}");
        assert_eq!(want.len(), 9);
        turn(&mut world, &mut hold, END, guard);
        assert!(shut(&world).is_empty(), "side {side}");
        // Moved by a script, it has no door beside it.
        world.objects.get_mut(&guard).unwrap().hex = 9_050;
        turn(&mut world, &mut hold, START, guard);
        assert_eq!(shut(&world), around(9_050));
    }
}

#[test]
fn a_hit_does_not_push_one() {
    let built = world(true);
    let mut world = World::new(&built.module, 0);
    let mut hold = hold(&built, &mut world);
    for (who, push) in [
        (object(f::R_GUARD), Some(0)),
        (object(f::R_MERCHANT), None),
        (DUDE, None),
        (0, None),
    ] {
        world.hook_args = vec![who as i32, DUDE as i32, 10];
        world.hook_returns.clear();
        hold.call(&mut world, HIT);
        assert_eq!(world.hook_returns.get(&4).copied(), push);
        assert_eq!(world.hook_returns.len(), usize::from(push.is_some()));
    }
}

/// A person beside it who shares its prototype would be shut in with it.
#[test]
fn a_prototype_shared_with_somebody_mobile_is_left_alone() {
    let built = world(true);
    let objects = |shared: bool| {
        let mut out = Vec::new();
        for (base, own) in [(f::GUARD, f::GUARD), (f::MERCHANT, f::MERCHANT)] {
            out.push(PlacedObject {
                kind: PlacedKind::Critter,
                base: Some(key(base)),
                pid: Some(pid(if shared { f::GUARD } else { own })),
                ..PlacedObject::default()
            });
        }
        out
    };
    let held = |shared| transpile::immobile::pids(&built.module, &objects(shared));
    assert_eq!(held(false), [pid(f::GUARD)]);
    assert!(held(true).is_empty());
}

#[test]
fn a_layer_without_one_has_neither_program_nor_hooks() {
    let rows = |built: &Built| -> Vec<(String, String, String)> {
        built
            .out
            .plan
            .hooks
            .iter()
            .filter(|h| h.point == TURN_HOOK || h.point == HIT_HOOK)
            .map(|h| (h.point.clone(), h.file.clone(), h.procedure.clone()))
            .collect()
    };
    let without = world(false);
    assert!(plan(&without).is_none() && rows(&without).is_empty());
    assert!(!without.module.globals.contains_key(&shut_global()));
    let with = world(true);
    let file = "mzzzhold.int".to_owned();
    assert_eq!(
        rows(&with),
        [
            (TURN_HOOK.to_owned(), file.clone(), TURN.to_owned()),
            (HIT_HOOK.to_owned(), file.clone(), HIT.to_owned()),
        ]
    );
    let global = |built: &Built| {
        let rows = &built.out.plan.global_scripts;
        rows.iter().filter(|r| r.file == file).count()
    };
    assert_eq!((global(&without), global(&with)), (0, 1));
    // Every other row and global keeps its number.
    let others = |built: &Built| -> Vec<(String, u32)> {
        let programs = built.out.plan.programs.iter();
        programs
            .filter(|p| p.kind != "immobile")
            .map(|p| (p.stem.clone(), p.row))
            .collect()
    };
    assert_eq!(others(&without), others(&with));
}

/// At the grid's edge a step leads nowhere: nothing on its own hex.
#[test]
fn at_the_edge_of_the_grid_its_own_hex_stays_free() {
    let built = world(true);
    let mut world = World::new(&built.module, 0);
    let mut hold = hold(&built, &mut world);
    let guard = object(f::R_GUARD);
    for hex in [0, 9_000, 9_001] {
        world.objects.get_mut(&guard).unwrap().hex = hex;
        turn(&mut world, &mut hold, START, guard);
        assert!(!shut(&world).contains(&hex));
        turn(&mut world, &mut hold, END, guard);
        assert!(shut(&world).is_empty(), "{hex}");
    }
}

/// The point's arguments and returns, as the engine lists them.
#[test]
fn the_hooks_are_the_engines() {
    for (number, name) in [(27, TURN_HOOK), (5, HIT_HOOK)] {
        let row = vault_vm::sfall::hook_row(number).expect("the hook");
        assert_eq!(row.name, name);
    }
}

/// The merchant with one package of type `package_type`, 30 hexes from
/// where he stands, and bolted down when `held`.
fn with_package(package_type: u8, held: bool) -> Built {
    const PACKAGE: u32 = 0x8E0;
    rt_support::build_with("", |s, _| {
        if held {
            s.immobile.insert(key(f::MERCHANT));
        }
        s.packages.insert(
            key(PACKAGE),
            SourcePackage {
                editor_id: Some("RtWalk".to_owned()),
                package_type,
                flags: 0,
                behaviour_flags: 0,
                type_flags: 0,
                schedule: None,
                location: Some(SourceLocation {
                    location_type: 0,
                    form: Some(key(f::R_GUARD)),
                    value: 0,
                    radius: 0,
                }),
                target: Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(f::R_GUARD)),
                    value: 0,
                    count: 0,
                }),
                conditions: Vec::new(),
                events: Vec::new(),
                topic: None,
                patrol_repeats: None,
            },
        );
        s.actors.get_mut(&key(f::MERCHANT)).unwrap().packages = vec![key(PACKAGE)];
    })
}

/// No package of one takes a step: neither a journey nor following; the
/// same packages walk somebody else.
#[test]
fn no_package_walks_one() {
    const FOLLOW: u8 = 1;
    const TRAVEL: u8 = 6;
    for kind in [FOLLOW, TRAVEL] {
        for held in [false, true] {
            let built = with_package(kind, held);
            let run = &built.module.runs[&key(f::MERCHANT)];
            assert_eq!(run.slots.len(), 1);
            if kind == FOLLOW {
                let wanted = if held { Runner::Wait } else { Runner::Follow };
                assert_eq!(run.slots[0].runner, wanted);
            }
            let asm = built.asm(built.program("critter", f::MERCHANT));
            assert_eq!(asm.contains("animate_move_obj_to_tile"), !held, "{kind}");
        }
    }
    let steps = |held: bool| {
        let built = with_package(TRAVEL, held);
        let (mut world, mut merchant) = built.run_merchant();
        world.objects.get_mut(&object(f::R_GUARD)).unwrap().hex = 20_130;
        // The guard's slot, as his map stores it.
        let asm = built.asm(built.program("critter", f::MERCHANT));
        for name in asm.lines().filter_map(|l| l.trim().strip_prefix(".name ")) {
            let guard = object(f::R_GUARD) as i32;
            world.exports.insert(name.as_bytes().to_vec(), guard);
        }
        for _ in 0..6 {
            built.tick(&mut world, &mut merchant);
        }
        world.moves.len()
    };
    assert!(steps(false) > 0, "somebody mobile walks there");
    assert_eq!(steps(true), 0);
}

/// Who is one, from the records of a plugin.
mod records {
    use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
    use fnv_esm::{
        ActorBase, Cell, Creature, CreatureData, FormId, LeveledEntry, LeveledKind, LeveledList,
        Npc, PlacedKind as Placing, PlacedRef, World,
    };
    use std::collections::BTreeSet;
    use transpile::immobile::FLAG_IMMOBILE;
    use transpile::ir::{FormKey, PlacedKind, PlacedObject, Placement, SimSlice};

    const PLUGIN: &str = "TestBolted.esm";
    const MODEL: u16 = 0x0040;
    const BASE_DATA: u16 = 0x0080;
    const TURRET: u32 = 0x810;
    const DOG: u32 = 0x811;
    const LISTED: u32 = 0x812;
    const NAMED: u32 = 0x813;
    const PAINTED: u32 = 0x814;
    const LIST: u32 = 0x815;
    const PERSON: u32 = 0x816;
    const LOOP: u32 = 0x817;

    fn creature(form: u32, flags: u32, template: Option<(u32, u16)>) -> Creature {
        let mut c = Creature::new(form, &format!("TB{form:x}"), "Thing", "creatures\\t.nif");
        c.base = Some(ActorBase {
            flags,
            template_flags: template.map_or(0, |t| t.1),
            ..ActorBase::default()
        });
        c.template = template.map(|t| FormId(t.0));
        c
    }

    #[test]
    fn the_flag_of_the_creature_that_supplies_the_body_counts() {
        let mut p = PluginBuilder::new();
        p.version(FALLOUT3_PLUGIN_VERSION)
            .master_file(true)
            .author("transpile tests");
        let robot = |mut c: Creature| {
            c.data = Some(CreatureData {
                creature_type: 6,
                ..CreatureData::default()
            });
            c
        };
        p.add(robot(creature(TURRET, FLAG_IMMOBILE, None)));
        p.add(creature(DOG, 0, None));
        p.add(LeveledList::new(
            LeveledKind::Creature,
            LIST,
            "TBList",
            vec![
                LeveledEntry::new(5, DOG, 1),
                LeveledEntry::new(1, TURRET, 1),
            ],
        ));
        // Its body from the list; only its name from it; the flag its own
        // and the body a dog's; its own template.
        p.add(creature(LISTED, 0, Some((LIST, MODEL))));
        p.add(robot(creature(NAMED, 0, Some((TURRET, BASE_DATA)))));
        p.add(robot(creature(PAINTED, FLAG_IMMOBILE, Some((DOG, MODEL)))));
        p.add(creature(LOOP, FLAG_IMMOBILE, Some((LOOP, MODEL))));
        // The bit means something else in a person's record.
        let mut person = Npc::new(PERSON, "TBPerson", "Person");
        person.base = Some(ActorBase {
            flags: FLAG_IMMOBILE,
            ..ActorBase::default()
        });
        p.add(person);
        let bases = [TURRET, DOG, LISTED, NAMED, PAINTED, PERSON, LOOP];
        let mut cell = CellSpec::new(Cell::exterior(0x804, 0, 0));
        cell.temporary = bases
            .iter()
            .map(|&base| {
                let kind = if base == PERSON {
                    Placing::Npc
                } else {
                    Placing::Creature
                };
                PlacedRef::new(kind, base + 0x100, base, [100.0, 300.0, 0.0], [0.0; 3])
            })
            .collect();
        p.world(WorldSpec::new(World::new(0x805, "TBoltedWorld")).with_cell(cell));

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(PLUGIN), p.build()).unwrap();
        let out = dir.path().join("mir");
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: vec![PLUGIN.to_owned()],
            out: out.clone(),
            slice: mir::Slice {
                name: "testbolted".into(),
                worldspace: "TBoltedWorld".into(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();
        let slice = SimSlice {
            name: "testbolted".into(),
            placement: Placement::new(
                bases
                    .iter()
                    .map(|&base| PlacedObject {
                        map: "tbolt".into(),
                        map_number: 1,
                        hex: 10_000 + base,
                        kind: PlacedKind::Critter,
                        object_id: Some(base),
                        reference: Some(FormKey::new(PLUGIN, base + 0x100)),
                        base: Some(FormKey::new(PLUGIN, base)),
                        ..PlacedObject::default()
                    })
                    .collect(),
            ),
            ..SimSlice::default()
        };
        let source = transpile::source::load(&mir::Mir::open(&out).unwrap(), &slice).unwrap();
        let wanted: BTreeSet<FormKey> = [TURRET, LISTED, LOOP]
            .iter()
            .map(|&f| FormKey::new(PLUGIN, f))
            .collect();
        assert_eq!(source.immobile, wanted);
        // A turret is a robot among them: not a plant, nor a robot on wheels.
        let turrets: BTreeSet<FormKey> = [TURRET, LISTED]
            .iter()
            .map(|&f| FormKey::new(PLUGIN, f))
            .collect();
        assert_eq!(source.turrets, turrets);
    }
}
