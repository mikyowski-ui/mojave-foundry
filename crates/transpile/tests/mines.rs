//! The mines the world laid (contracts 14.112): who sets one off and after
//! what time, whom the explosion hurts, and that one taken up is a thing
//! like any other. Synthetic data, run in the VM.

mod rt_support;

use emit::map::ScriptSite;
use rt_support::{Built, DUDE, Instance, Obj, World, f, key, object, pid};
use transpile::ir::{FormKey, PlacedKind, PlacedMine, PlacedObject};
use vault_formats::geometry::HexGrid;

const HEX: i32 = 15_100;
const MINE: u32 = 900;

fn mine(owner: Option<FormKey>) -> PlacedMine {
    PlacedMine {
        reach: 2,
        delay: [2, 30],
        blast: 3,
        damage: [40, 80],
        kind: 6,
        experience: 5,
        owner,
    }
}

fn laid(owner: Option<FormKey>, hidden: bool) -> Built {
    rt_support::build_placing(
        "",
        PlacedObject {
            map: rt_support::MAP.to_owned(),
            map_number: 1,
            hex: HEX as u32,
            kind: PlacedKind::Item,
            object_id: Some(MINE),
            pid: Some(pid(f::MISC)),
            reference: Some(key(0xD00)),
            base: Some(key(f::MISC)),
            hidden,
            mine: Some(mine(owner)),
            ..PlacedObject::default()
        },
    )
}

/// The world with the mine in it, and its program.
fn world(built: &Built) -> (World, Instance) {
    let mut world = World::new(&built.module, 8);
    world.objects.insert(
        MINE,
        Obj {
            pid: pid(f::MISC) as i32,
            hex: HEX,
            ..Obj::default()
        },
    );
    let plan = built.out.plan.programs.iter().find(|p| p.kind == "mines");
    let plan = plan.expect("the mines' program");
    let program = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    (world, program)
}

/// `who` steps on the hex `steps` east of the mine; the times the mine got.
fn step(world: &mut World, program: &mut Instance, who: u32, steps: i32) -> Vec<Vec<i32>> {
    world.objects.get_mut(&who).unwrap().hex = HexGrid::step(HEX, 1, steps).unwrap();
    world.calls.clear();
    world.self_obj = 0;
    world.source_obj = who;
    program.call(world, "spatial_p_proc");
    world.calls_of("add_timer_event")
}

fn go_off(world: &mut World, program: &mut Instance) {
    world.self_obj = MINE;
    world.fixed_param = 1;
    program.call(world, "timed_event_p_proc");
}

#[test]
fn the_player_sets_one_off_after_the_time_his_skill_gives() {
    let built = laid(None, false);
    let (mut world, mut program) = world(&built);
    for (skill, ticks) in [(0, 2), (50, 16), (100, 30), (180, 30)] {
        world.skills.insert(11, skill);
        let asked = step(&mut world, &mut program, DUDE, 2);
        assert_eq!(asked, [vec![MINE as i32, ticks, 1]], "at {skill}");
    }
    // The spatial script fires within its reach only; looked for from
    // farther off, the mine is not found.
    assert!(step(&mut world, &mut program, DUDE, 3).is_empty());
}

#[test]
fn it_is_attached_to_the_item_and_around_it() {
    let built = laid(None, false);
    let sites: Vec<ScriptSite> = built
        .out
        .plan
        .maps
        .iter()
        .flat_map(|m| &m.attachments)
        .filter(|a| {
            let programs = &built.out.plan.programs;
            programs
                .iter()
                .any(|p| p.kind == "mines" && p.row == a.script_index)
        })
        .map(|a| a.site)
        .collect();
    assert_eq!(sites.len(), 2);
    assert!(sites.contains(&ScriptSite::Spatial {
        hex: HEX,
        elevation: 0,
        radius: 2,
    }));
    assert!(
        sites
            .iter()
            .any(|s| matches!(s, ScriptSite::Object { id: MINE, .. }))
    );
}

#[test]
fn people_set_one_off_in_a_fight_only_and_neither_party_nor_owners_side() {
    let guard = object(f::R_GUARD);
    for owner in [None, Some(key(f::GUARD)), Some(key(f::MERCHANT))] {
        let own = owner == Some(key(f::GUARD));
        let built = laid(owner, false);
        let (mut world, mut program) = world(&built);
        assert!(step(&mut world, &mut program, guard, 1).is_empty());
        world.combat = true;
        let asked = step(&mut world, &mut program, guard, 1);
        assert_eq!(asked.is_empty(), own);
        world.party.insert(guard);
        assert!(step(&mut world, &mut program, guard, 1).is_empty());
    }
}

#[test]
fn a_hidden_one_waits() {
    let built = laid(None, true);
    let (mut world, mut program) = world(&built);
    world.hidden.insert(MINE);
    assert!(step(&mut world, &mut program, DUDE, 1).is_empty());
    world.hidden.clear();
    assert!(!step(&mut world, &mut program, DUDE, 1).is_empty());
}

#[test]
fn the_explosion_hurts_everybody_near_less_the_farther_off() {
    let built = laid(None, false);
    for combat in [false, true] {
        let (mut world, mut program) = world(&built);
        world.combat = combat;
        world.rng = Some(7);
        step(&mut world, &mut program, DUDE, 0);
        let guard = object(f::R_GUARD);
        world.objects.get_mut(&guard).unwrap().hex = HexGrid::step(HEX, 4, 3).unwrap();
        let merchant = object(f::R_MERCHANT);
        world.objects.get_mut(&merchant).unwrap().hex = HexGrid::step(HEX, 2, 4).unwrap();
        go_off(&mut world, &mut program);
        let hurt = world.calls_of("critter_damage");
        assert_eq!(hurt.len(), 2, "{hurt:?}");
        for (who, from, to) in [(DUDE, 40, 80), (guard, 10, 20)] {
            let one = hurt.iter().find(|c| c[0] == who as i32).unwrap();
            assert!((from..=to).contains(&one[1]), "{one:?}");
            assert_eq!(one[2], 6);
        }
        assert_eq!(world.calls_of("explosion").len(), usize::from(!combat));
        assert!(!world.objects.contains_key(&MINE), "it is gone");
    }
}

#[test]
fn whom_it_throws_to_another_hex_it_hurts_once() {
    let built = laid(None, false);
    let guard = object(f::R_GUARD);
    let merchant = object(f::R_MERCHANT);
    // On its hex and beside it, two on one hex; thrown every way there is.
    for side in 0..6 {
        let (mut world, mut program) = world(&built);
        world.thrown = Some((side, 1));
        step(&mut world, &mut program, DUDE, 0);
        for who in [guard, merchant] {
            world.objects.get_mut(&who).unwrap().hex = HexGrid::step(HEX, 4, 1).unwrap();
        }
        go_off(&mut world, &mut program);
        let mut hurt: Vec<i32> = world
            .calls_of("critter_damage")
            .iter()
            .map(|c| c[0])
            .collect();
        hurt.sort_unstable();
        assert_eq!(hurt, [DUDE as i32, merchant as i32, guard as i32]);
        assert_ne!(world.objects[&DUDE].hex, HEX);
    }
}

#[test]
fn one_taken_up_is_a_plain_one() {
    let built = laid(None, false);
    for (who, experience) in [(DUDE, 1), (object(f::R_GUARD), 0)] {
        let (mut world, mut program) = world(&built);
        step(&mut world, &mut program, DUDE, 1);
        world.self_obj = MINE;
        world.source_obj = who;
        program.call(&mut world, "pickup_p_proc");
        assert_eq!(world.calls_of("script_overrides").len(), 1);
        assert_eq!(world.calls_of("give_exp_points").len(), experience);
        assert!(!world.objects.contains_key(&MINE), "its time is gone too");
        let has = world.carried(who);
        assert_eq!(has.iter().filter(|p| **p == pid(f::MISC) as i32).count(), 1);
        assert_eq!(world.created.last().unwrap().3, -1, "no script");
    }
}
