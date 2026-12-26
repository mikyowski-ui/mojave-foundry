//! Health by number (contracts 14.73): `GetHealthPercentage` is the
//! source's 0 to 1, a script's Health is read, set, added and taken in the
//! source's scale by one factor (the table's `hp_scale` for people, the
//! source's rule over Fallout 2's for the player), and current hit points
//! are the engine's stat 35 when it answers, else the maximum of a living
//! critter. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{World, build_with, f, object};
use transpile::lowered::HealthScale;

/// A merchant of `max` hit points at `now` (what stat 35 answers; `None`
/// is today's engine, which answers 0), run once.
fn run(
    script: &str,
    scale: f32,
    max: i32,
    now: Option<i32>,
    dead: bool,
) -> (World, rt_support::Built) {
    let built = build_with(script, |_, facts| {
        facts.health = HealthScale {
            people: scale,
            player: [100, 20, 10],
            ..HealthScale::default()
        };
    });
    let (mut world, mut merchant) = built.run_merchant();
    let me = object(f::R_MERCHANT);
    world.hp_max.insert(me, max);
    if let Some(now) = now {
        world.hp_now.insert(me, now);
    }
    if dead {
        world.objects.get_mut(&me).unwrap().damage = 1;
    }
    built.tick(&mut world, &mut merchant);
    (world, built)
}

const PERCENT: &str = "set RtResult to 0\n\
     set RtResult2 to 0\n\
     if GetHealthPercentage < .5\n set RtResult to 1\n endif\n\
     if GetHealthPercentage <= .5\n set RtResult2 to 1\n endif\n";

#[test]
fn health_percentage_is_a_fraction_at_each_percent() {
    // (hit points of 100, `< .5`, `<= .5`). An answer of 0 for a living
    // critter is today's engine: not known to be hurt, so whole. The dead
    // read 0 (next test).
    for (now, below, at_most) in [(0, 0, 0), (49, 1, 1), (50, 0, 1), (51, 0, 0), (100, 0, 0)] {
        let (world, built) = run(PERCENT, 1.0, 100, Some(now), false);
        assert_eq!(world.globals[built.result(1)], below, "{now} < .5");
        assert_eq!(world.globals[built.result(2)], at_most, "{now} <= .5");
    }
}

#[test]
fn health_percentage_of_the_dead_is_zero_and_of_the_unknown_is_whole() {
    let (world, built) = run(PERCENT, 1.0, 100, Some(100), true);
    assert_eq!(world.globals[built.result(1)], 1, "a dead person reads 0");
    // Today's engine answers 0 for stat 35: a living critter is not known
    // to be hurt, not at 0 percent.
    let (world, built) = run(PERCENT, 1.0, 100, None, false);
    assert_eq!(world.globals[built.result(1)], 0);
    assert_eq!(world.globals[built.result(2)], 0);
    let (world, built) = run(PERCENT, 1.0, 100, None, true);
    assert_eq!(world.globals[built.result(1)], 1);
}

#[test]
fn a_whole_percent_beside_it_stays_a_percent() {
    let script = "set RtResult to 0\n\
         if GetHealthPercentage < 50\n set RtResult to 1\n endif\n\
         set RtResult2 to 0\n\
         if GetHealthPercentage <= 33\n set RtResult2 to 1\n endif\n";
    for (now, a, b) in [
        (0, 0, 0),
        (32, 1, 1),
        (33, 1, 1),
        (34, 1, 0),
        (49, 1, 0),
        (50, 0, 0),
        (100, 0, 0),
    ] {
        let (world, built) = run(script, 1.0, 100, Some(now), false);
        assert_eq!(world.globals[built.result(1)], a, "{now} < 50");
        assert_eq!(world.globals[built.result(2)], b, "{now} <= 33");
    }
}

#[test]
fn health_reads_in_the_sources_scale() {
    // Stockholm: 6 hit points of ours stand for 12 of the source's at half.
    let script = "set RtResult to 0\n\
         if GetActorValue Health <= 10\n set RtResult to 1\n endif\n\
         if GetBaseActorValue Health >= 12\n set RtResult2 to 1\n endif\n";
    let (world, built) = run(script, 0.5, 6, Some(6), false);
    assert_eq!(world.globals[built.result(1)], 0, "unhurt is 12, not 6");
    assert_eq!(
        world.globals[built.result(2)],
        1,
        "the base is the source's maximum"
    );
    let (world, built) = run(script, 0.5, 6, Some(5), false);
    assert_eq!(world.globals[built.result(1)], 1, "10 of 12 is at most 10");
    // With today's engine, a living one is not known to be hurt.
    let (world, built) = run(script, 0.5, 6, None, false);
    assert_eq!(world.globals[built.result(1)], 0);
    let (world, built) = run(script, 0.5, 6, Some(6), true);
    assert_eq!(world.globals[built.result(1)], 1, "the dead read 0");
}

/// The hit points taken: a loss is a negative `critter_heal`, no hit.
fn take_of(world: &World) -> Vec<i32> {
    assert!(world.calls_of("critter_damage").is_empty());
    let given = world.calls_of("critter_heal");
    given.iter().map(|c| -c[1]).filter(|n| *n > 0).collect()
}

#[test]
fn health_changes_are_scaled_by_the_same_factor() {
    // A source 25 is a quarter of a 100 and 10 of a 40 (factor .4).
    let (world, _) = run("DamageActorValue Health 25\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![10]);
    // At least 1; an instant kill stays.
    let (world, _) = run("DamageActorValue Health 1\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![1]);
    let (world, _) = run("DamageActorValue Health 1000\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![1000]);
    // A restore of 50 is 20; a mod of -50 is a loss of 20.
    let (world, _) = run("RestoreActorValue Health 50\n", 0.4, 40, Some(10), false);
    assert_eq!(
        world.calls_of("critter_heal"),
        vec![vec![object(f::R_MERCHANT) as i32, 20]]
    );
    let (world, _) = run("ModActorValue Health -50\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![20]);
}

#[test]
fn a_set_goes_to_the_scaled_figure_and_never_kills_at_one_or_more() {
    // Set 50 of the source is 20 of ours: from 40 (unknown: the maximum)
    // a loss of 20.
    let (world, _) = run("SetActorValue Health 50\n", 0.4, 40, None, false);
    assert_eq!(take_of(&world), vec![20]);
    // Set 1 is at least 1 of ours: a loss of 39 of 40, not a kill.
    let (world, _) = run("SetActorValue Health 1\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![39]);
    // Set above the maximum heals (capped by the engine) nothing taken.
    let (world, _) = run("SetActorValue Health 500\n", 0.4, 40, Some(10), false);
    assert!(take_of(&world).is_empty());
    assert_eq!(world.calls_of("critter_heal")[0][1], 40);
}

#[test]
fn the_players_factor_is_his_maximum_over_the_sources_rule_for_him() {
    // Source rule: 100 + 5 * 20 + level 7 * 10 = 270; Fallout 2's maximum
    // 54: a factor of one fifth, so a source 25 is 5.
    let built = build_with("player.DamageActorValue Health 25\n", |_, facts| {
        facts.health = HealthScale {
            people: 0.4,
            player: [100, 20, 10],
            ..HealthScale::default()
        };
    });
    let (mut world, mut merchant) = built.run_merchant();
    world.level = 7;
    world.stats.insert(7, 54);
    built.tick(&mut world, &mut merchant);
    assert_eq!(take_of(&world), vec![5]);
}

#[test]
fn a_small_gain_is_one_with_the_chance_of_its_fraction() {
    // Regeneration of 1 a tick at a factor of .4: over many ticks 0.4 a tick.
    let built = build_with("RestoreActorValue Health 1\n", |_, facts| {
        facts.health = HealthScale {
            people: 0.4,
            player: [0; 3],
            ..HealthScale::default()
        };
    });
    let (mut world, mut merchant) = built.run_merchant();
    let me = object(f::R_MERCHANT);
    world.hp_max.insert(me, 40);
    world.hp_now.insert(me, 10);
    world.rng = Some(1);
    for _ in 0..2000 {
        built.tick(&mut world, &mut merchant);
    }
    let heals = world.calls_of("critter_heal");
    assert_eq!(heals.len(), 2000);
    let total: i32 = heals.iter().map(|c| c[1]).sum();
    assert!(heals.iter().all(|c| c[1] == 0 || c[1] == 1));
    assert!((700..=900).contains(&total), "{total} of 2000 at .4 a tick");
    // A loss of the same size keeps its at least 1.
    let (world, _) = run("DamageActorValue Health 1\n", 0.4, 40, Some(40), false);
    assert_eq!(take_of(&world), vec![1]);
    // A gain that scales to 1 or more is rounded as before.
    let (world, _) = run("RestoreActorValue Health 5\n", 0.4, 40, Some(10), false);
    assert_eq!(world.calls_of("critter_heal")[0][1], 2);
}

fn with(script: &str, edit: impl FnOnce(&mut HealthScale)) -> (World, rt_support::Built) {
    let built = build_with(script, |_, facts| edit(&mut facts.health));
    let (mut world, mut merchant) = built.run_merchant();
    world.hp_max.insert(object(f::R_MERCHANT), 40);
    built.tick(&mut world, &mut merchant);
    (world, built)
}

#[test]
fn reset_health_heals_to_the_maximum_and_leaves_the_dead() {
    let (world, _) = with("ResetHealth\n", |_| {});
    assert_eq!(
        world.calls_of("critter_heal"),
        vec![vec![object(f::R_MERCHANT) as i32, 40]]
    );
    assert_eq!(
        world.calls_of("mod_critter_heal_injury"),
        vec![vec![object(f::R_MERCHANT) as i32, 0x7C]]
    );
    // A dead one is not raised.
    let built = build_with("ResetHealth\n", |_, _| {});
    let (mut world, mut merchant) = built.run_merchant();
    world
        .objects
        .get_mut(&object(f::R_MERCHANT))
        .unwrap()
        .damage = 1;
    built.tick(&mut world, &mut merchant);
    assert!(world.calls_of("critter_heal").is_empty());
}

#[test]
fn radiation_restored_is_radiation_dec_in_our_scale_for_the_player() {
    let (world, _) = with("player.RestoreActorValue RadiationRads 1000\n", |h| {
        h.rads = 0.5
    });
    assert_eq!(
        world.calls_of("radiation_dec"),
        vec![vec![rt_support::DUDE as i32, 500]]
    );
    let (world, _) = with("player.ModActorValue RadiationRads 20\n", |h| h.rads = 0.5);
    assert_eq!(
        world.calls_of("radiation_inc"),
        vec![vec![rt_support::DUDE as i32, 10]]
    );
    // Not the player: dropped and reported.
    let built = build_with("RestoreActorValue RadiationRads 1000\n", |_, _| {});
    assert!(built.fallbacks().iter().any(|r| r.contains("radiation")));
}

#[test]
fn the_players_radiation_is_read_in_the_sources_scale() {
    let script = "if player.GetActorValue RadiationRads > 100\n\
                  player.RestoreActorValue RadiationRads 1000\nendif\n";
    // Ours 60 at a scale of 0.5 is the source's 120; 40 is 80.
    for (ours, cured) in [(60, true), (40, false)] {
        let built = build_with(script, |_, facts| facts.health.rads = 0.5);
        let (mut world, mut merchant) = built.run_merchant();
        world.stats.insert(37, ours);
        built.tick(&mut world, &mut merchant);
        assert_eq!(!world.calls_of("radiation_dec").is_empty(), cured, "{ours}");
    }
}

#[test]
fn a_doctor_clears_crippled_legs_and_an_arm_and_leaves_the_dead() {
    let me = object(f::R_MERCHANT);
    let run_with = |state: i32, script: &str| {
        let built = build_with(script, |_, _| {});
        let (mut world, mut merchant) = built.run_merchant();
        world.hp_max.insert(me, 40);
        world.objects.get_mut(&me).unwrap().damage = state;
        built.tick(&mut world, &mut merchant);
        world.objects[&me].damage
    };
    // Both legs and an arm (4 | 8 | 16): ResetHealth clears them.
    assert_eq!(run_with(4 | 8 | 16, "ResetHealth\n"), 0);
    // The eyes (0x40) and the other arm too.
    assert_eq!(run_with(0x7C, "ResetHealth\n"), 0);
    // One limb by its own restore leaves the others.
    assert_eq!(
        run_with(4 | 8 | 16, "RestoreActorValue LeftMobilityCondition 100\n"),
        8 | 16
    );
    // Dead (bit 1): left as it is.
    assert_eq!(run_with(1 | 4 | 16, "ResetHealth\n"), 1 | 4 | 16);
}

#[test]
fn a_set_to_one_makes_the_hurt_whole_first_and_never_kills() {
    // He is at 20 of 40 and the engine cannot say so (stat 35 reads 0):
    // heal to the maximum, then take maximum less the target.
    let (world, _) = run("SetActorValue Health 1\n", 0.4, 40, None, false);
    let me = object(f::R_MERCHANT) as i32;
    assert_eq!(world.calls_of("critter_heal")[0], vec![me, 40]);
    assert_eq!(take_of(&world), vec![39]);
}
