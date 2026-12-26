//! `IsPlayerTagSkill` (contracts 14.152): the engine's `metarule` 40 by the
//! source skill's engine skill. Synthetic data, run in the VM.

mod rt_support;

use rt_support::build_with;

/// The source skill and the engine skill it is (Fallout 2 order).
const TABLE: [(&str, i32); 15] = [
    ("Barter", 15),
    ("BigGuns", 1),
    ("EnergyWeapons", 2),
    ("Explosives", 11),
    ("Lockpick", 9),
    ("Medicine", 7),
    ("MeleeWeapons", 4),
    ("Repair", 13),
    ("Science", 12),
    ("SmallGuns", 0),
    ("Guns", 0),
    ("Sneak", 8),
    ("Speech", 14),
    ("Survival", 17),
    ("Unarmed", 3),
];

/// `RtResult` after one run of the script, the player's tags being `tags`.
fn run(script: &str, tags: &[i32]) -> i32 {
    let built = build_with(script, |_, _| {});
    let (mut world, mut merchant) = built.run_merchant();
    world.tagged.extend(tags);
    built.tick(&mut world, &mut merchant);
    world.globals[built.result(1)]
}

#[test]
fn a_tag_skill_is_asked_of_the_engine_by_its_own_skill() {
    for (name, skill) in TABLE {
        let script =
            format!("set RtResult to 0\nif IsPlayerTagSkill {name}\n set RtResult to 1\nendif\n");
        assert_eq!(run(&script, &[skill]), 1, "{name} tagged");
        let others: Vec<i32> = (0..18).filter(|s| *s != skill).collect();
        assert_eq!(run(&script, &others), 0, "{name} not tagged");
    }
}
