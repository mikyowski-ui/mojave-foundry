//! Who shoots at all (contracts 14.166): the chance without distance never
//! makes anybody but a coward run, the chance that is rolled only loses the
//! penalty for strength, and the player's half of it (contracts 14.204).
//! Synthetic data, run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, f, key, object, pid};
use transpile::aim::{CHANCE, HOOK, PER_STRENGTH, PLAYER_GETS_BACK, STAND, TURRETS_GET_BACK};
use transpile::ir::AiData;
use transpile::lowered::ProgramPlan;
use vault_vm::RunOutcome;

/// Hexes away or not: argument 6.
const FAR: i32 = 1;
const RUNS: i32 = 0;
/// Attack types, argument 5: the right hand's first; a punch; a kick.
const RIGHT_FIRST: i32 = 2;
const PUNCH: i32 = 4;
const KICK: i32 = 5;

/// The world with a rifle that asks 7 and a pistol that asks 5, its guard
/// a coward when `coward`.
fn world(coward: bool) -> Built {
    world_with(coward, false)
}

/// [`world`], its guard a turret when `turret`.
fn world_with(coward: bool, turret: bool) -> Built {
    rt_support::build_with("", |s, facts| {
        facts.strengths.insert(pid(f::RIFLE), 7);
        facts.strengths.insert(pid(f::PISTOL), 5);
        // Many more, so that the search has something to search.
        for n in 0..90 {
            facts.strengths.insert(0x400 + 2 * n, (n % 9) as i32 + 1);
        }
        if turret {
            s.turrets.insert(key(f::GUARD));
        }
        let guard = s.actors.get_mut(&key(f::GUARD)).unwrap();
        guard.ai = Some(AiData {
            aggression: 1,
            confidence: if coward { 0 } else { 3 },
            ..AiData::default()
        });
    })
}

fn plan(built: &Built) -> Option<&ProgramPlan> {
    built.out.plan.programs.iter().find(|p| p.kind == "aim")
}

struct Scene {
    world: World,
    aim: Instance,
    /// The attack type the hook names.
    attack: i32,
}

impl Scene {
    /// The guard with `weapon` in hand and `strength`.
    fn new(built: &Built, weapon: u32, strength: i32) -> Self {
        let mut world = World::new(&built.module, 0);
        let plan = plan(built).expect("the program");
        let aim = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        let guard = object(f::R_GUARD);
        let item = rt_support::Obj {
            pid: weapon as i32,
            ..rt_support::Obj::default()
        };
        world.objects.insert(900, item);
        world.objects.get_mut(&guard).unwrap().slots[1] = 900;
        world.strengths.insert(guard, strength);
        Self {
            world,
            aim,
            attack: RIGHT_FIRST,
        }
    }

    /// What the hook makes of a chance, and the instructions it took.
    fn asked(&mut self, who: u32, raw: i32, distance: i32) -> (Option<i32>, usize) {
        self.world.hook_returns.clear();
        self.world.hook_args = vec![raw.min(95), who as i32, 1, 8, 0, self.attack, distance, raw];
        let program = &self.aim.vm.program;
        let index = program.find_procedure(CHANCE.as_bytes(), true).unwrap();
        self.aim.vm.prepare_host_call(index, true).unwrap();
        let mut count = 1;
        while self.aim.vm.run(&mut self.world, 1).unwrap() == RunOutcome::Budget {
            count += 1;
        }
        (self.world.hook_returns.get(&0).copied(), count)
    }

    fn chance(&mut self, who: u32, raw: i32, distance: i32) -> Option<i32> {
        self.asked(who, raw, distance).0
    }
}

#[test]
fn nobody_runs_because_the_chance_is_low() {
    let mut s = Scene::new(&world(false), pid(f::PISTOL), 5);
    let guard = object(f::R_GUARD);
    for raw in [-120, -30, 0, 9, 33, STAND - 1] {
        assert_eq!(s.chance(guard, raw, RUNS), Some(STAND), "{raw}");
    }
    for raw in [STAND, 95, 140] {
        assert_eq!(s.chance(guard, raw, RUNS), None, "{raw}");
    }
}

#[test]
fn the_chance_that_is_rolled_stays_the_engines() {
    let mut s = Scene::new(&world(false), pid(f::PISTOL), 5);
    for raw in [-120, -30, 0, 9, 95, 140] {
        assert_eq!(s.chance(object(f::R_GUARD), raw, FAR), None, "{raw}");
    }
}

#[test]
fn a_weapon_too_heavy_costs_others_nothing() {
    let built = world(false);
    let guard = object(f::R_GUARD);
    let mut s = Scene::new(&built, pid(f::RIFLE), 5);
    assert_eq!(s.chance(guard, -22, FAR), Some(18));
    assert_eq!(s.chance(guard, 50, FAR), Some(90));
    // Never above the cap.
    assert_eq!(s.chance(guard, 70, FAR), Some(95));
    assert_eq!(s.chance(guard, 140, FAR), Some(95));
    // Strong enough, or no weapon in hand: the engine's own.
    for (weapon, strength) in [(pid(f::RIFLE), 7), (pid(f::RIFLE), 9), (0x399, 1)] {
        let mut s = Scene::new(&built, weapon, strength);
        assert_eq!(s.chance(guard, 40, FAR), None, "{weapon:x} {strength}");
    }
    s.world.objects.get_mut(&guard).unwrap().slots[1] = 0;
    assert_eq!(s.chance(guard, 40, FAR), None);
}

/// Every weapon's own strength is found, and none for a PID between.
#[test]
fn each_weapon_has_its_own_strength() {
    let built = world(false);
    let guard = object(f::R_GUARD);
    for n in 0..90 {
        let mut s = Scene::new(&built, 0x400 + 2 * n, 0);
        let asks = (n % 9) as i32 + 1;
        assert_eq!(s.chance(guard, -100, FAR), Some(20 * asks - 100), "{n}");
        let mut s = Scene::new(&built, 0x401 + 2 * n, 0);
        assert_eq!(s.chance(guard, -100, FAR), None, "{n}");
    }
}

/// What the engine goes on with: the hook's answer, else its own chance.
fn used(s: &mut Scene, who: u32, raw: i32, distance: i32) -> i32 {
    s.chance(who, raw, distance).unwrap_or(raw.min(95))
}

#[test]
fn one_strong_enough_keeps_the_engines_chance_to_the_point() {
    let built = world(false);
    for strength in 7..=10 {
        let mut s = Scene::new(&built, pid(f::RIFLE), strength);
        for raw in -130..=150 {
            let chance = used(&mut s, object(f::R_GUARD), raw, FAR);
            assert_eq!(chance, raw.min(95), "strength {strength}");
        }
    }
}

/// The player with a rifle that asks 7 in the right hand, a pistol that asks
/// 5 in the left, and `strength`.
fn player(built: &Built, strength: i32) -> Scene {
    let mut s = Scene::new(built, pid(f::RIFLE), 5);
    let pistol = rt_support::Obj {
        pid: pid(f::PISTOL) as i32,
        ..rt_support::Obj::default()
    };
    s.world.objects.insert(901, pistol);
    s.world.objects.get_mut(&DUDE).unwrap().slots = [0, 900, 901];
    s.world.stats.insert(0, strength);
    s
}

/// Half is the owner's choice (contracts 14.204): whoever makes another
/// changes the number here too.
#[test]
fn the_player_pays_half_for_the_weapon_he_attacks_with() {
    assert_eq!((PLAYER_GETS_BACK, PER_STRENGTH), (10, 20));
    let built = world(false);
    for strength in 1..=10 {
        let mut s = player(&built, strength);
        // Left hand, right hand, each with its two ways to attack.
        for (attack, asks) in [(0, 5), (1, 5), (2, 7), (3, 7)] {
            s.attack = attack;
            let back = 10 * (asks - strength).max(0);
            for raw in -130..=150 {
                let chance = used(&mut s, DUDE, raw, FAR);
                let what = format!("strength {strength}, attack {attack}, {raw}");
                assert_eq!(chance, (raw.min(95) + back).min(95), "{what}");
            }
        }
    }
}

/// A punch or a kick asks no strength, whatever he holds, and an empty hand
/// has nothing given back for the gun in the other.
#[test]
fn a_punch_gets_nothing_for_the_gun_in_his_hand() {
    let built = world(false);
    let mut s = player(&built, 1);
    for attack in [PUNCH, KICK] {
        s.attack = attack;
        for raw in [-60, 0, 40, 95, 140] {
            assert_eq!(s.chance(DUDE, raw, FAR), None, "{attack} {raw}");
        }
    }
    s.world.objects.get_mut(&DUDE).unwrap().slots = [0, 900, 0];
    for (attack, chance) in [(0, None), (1, None), (2, Some(60)), (3, Some(60))] {
        s.attack = attack;
        assert_eq!(s.chance(DUDE, 0, FAR), chance, "{attack}");
    }
}

/// "At least 80" is the answer to a question only an AI has.
#[test]
fn the_player_gets_no_answer_without_distance() {
    let mut s = player(&world(false), 1);
    for attack in 0..=KICK {
        s.attack = attack;
        for raw in -130..=150 {
            assert_eq!(s.chance(DUDE, raw, RUNS), None, "{attack} {raw}");
        }
    }
}

#[test]
fn a_coward_still_runs() {
    let mut s = Scene::new(&world(true), pid(f::RIFLE), 5);
    let guard = object(f::R_GUARD);
    assert_eq!(s.chance(guard, 9, RUNS), None);
    assert_eq!(s.chance(object(f::R_MERCHANT), 9, RUNS), Some(STAND));
    // The penalty is taken off all the same.
    assert_eq!(s.chance(guard, 9, FAR), Some(49));
}

/// Half is the owner's choice for now (contracts 14.166): whoever makes
/// another changes the number here too.
#[test]
fn a_turret_pays_half_for_its_heavy_gun() {
    assert_eq!((TURRETS_GET_BACK, PER_STRENGTH), (10, 20));
    let built = world_with(false, true);
    let turret = object(f::R_GUARD);
    // Six points short of the rifle, then one, then none.
    for (strength, back) in [(1, 60), (6, 10), (7, 0), (9, 0)] {
        let mut s = Scene::new(&built, pid(f::RIFLE), strength);
        for raw in -130..=150 {
            let chance = used(&mut s, turret, raw, FAR);
            assert_eq!(chance, (raw + back).min(95), "strength {strength}");
        }
    }
    let mut s = Scene::new(&built, pid(f::RIFLE), 1);
    assert_eq!(s.chance(turret, 9, RUNS), Some(STAND));
    // Somebody else in the same layer pays nothing.
    let other = object(f::R_MERCHANT);
    s.world.objects.get_mut(&other).unwrap().slots[1] = 900;
    s.world.strengths.insert(other, 1);
    assert_eq!(s.chance(other, -100, FAR), Some(20));
}

/// The engine asks at every shot and for every hex an AI looks at.
#[test]
fn an_answer_is_short() {
    let guard = object(f::R_GUARD);
    for turret in [false, true] {
        let mut s = Scene::new(&world_with(false, turret), 0x400 + 2 * 44, 0);
        s.world.objects.get_mut(&DUDE).unwrap().slots[1] = 900;
        s.world.stats.insert(0, 1);
        let player = s.asked(DUDE, 40, FAR).1;
        let (far, runs) = (s.asked(guard, 40, FAR).1, s.asked(guard, 5, RUNS).1);
        println!("turret {turret}: player {player}, far {far}, runs {runs}");
        assert!(player < 200, "{player}");
        assert!(far < 200, "{far}");
        assert!(runs < 60, "{runs}");
    }
}

#[test]
fn it_is_there_when_the_layer_has_weapons_and_moves_no_other_row() {
    let (with, without) = (world(false), rt_support::build_with("", |_, _| {}));
    assert!(plan(&without).is_none());
    let file = format!("{}.int", plan(&with).unwrap().stem);
    let rows: Vec<_> = with
        .out
        .plan
        .hooks
        .iter()
        .filter(|r| r.file == file)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].point.as_str(), rows[0].procedure.as_str()),
        (HOOK, CHANCE)
    );
    let global = with.out.plan.global_scripts.iter();
    assert_eq!(global.filter(|r| r.file == file).count(), 1);
    let others = |built: &Built| -> Vec<(String, u32)> {
        let programs = built.out.plan.programs.iter();
        programs
            .filter(|p| p.kind != "aim")
            .map(|p| (p.stem.clone(), p.row))
            .collect()
    };
    assert_eq!(others(&without), others(&with));
}
