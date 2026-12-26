//! People who stand by the player in a fight (contracts 14.126): who may by
//! the records and the scripts, against whom, and when nobody does.
//! Synthetic data, run in the VM: the merchant may help, the guard strikes.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, direction, f, key, object};
use transpile::helpers::{
    HIT, HIT_HOOK, REACH, ROLL, ROLL_HOOK, TEAM, TURN, TURN_HOOK, acting_global, doing_global,
    striker_global,
};
use transpile::ir::AiData;
use transpile::runtime_state::{self as rt, hostility};
use transpile::source::{SourceLocation, SourcePackage, SourceRelation, SourceTarget};
use vault_vm::RunOutcome;

const ASKED: i32 = 5;
const OWN_TURN: i32 = 4;
const START: i32 = 1;
const END: i32 = 0;
const FIGHT_OVER: i32 = -2;
const ALLY: Option<u32> = Some(2);
const FRIEND: Option<u32> = Some(3);
const ENEMY: Option<u32> = Some(1);

fn helper() -> u32 {
    object(f::R_MERCHANT)
}

fn guard() -> u32 {
    object(f::R_GUARD)
}

/// The world with the merchant's assistance and its faction's reaction to
/// the player's; the guard is hostile when `raider`.
fn world_of(script: &str, assistance: u8, reaction: Option<u32>, raider: bool) -> Built {
    build_with(script, |s, _| {
        s.actors.get_mut(&key(f::MERCHANT)).unwrap().ai = Some(AiData {
            aggression: 1,
            confidence: 3,
            assistance,
            ..AiData::default()
        });
        s.actors.get_mut(&key(f::GUARD)).unwrap().ai = Some(AiData {
            aggression: if raider { 2 } else { 0 },
            confidence: 3,
            ..AiData::default()
        });
        if reaction.is_some() {
            let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
            town.relations.push(SourceRelation {
                other: key(f::PLAYER_FACTION),
                modifier: 0,
                reaction,
            });
        }
    })
}

/// A fight: the world, the hook program and the merchant's.
struct Fight {
    built: Built,
    world: World,
    hook: Instance,
    merchant: Instance,
}

impl Fight {
    fn new(built: Built) -> Self {
        let (mut world, merchant) = built.run_merchant();
        let plan = built
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "helpers")
            .expect("the helpers' program");
        let hook = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        world.combat = true;
        Self {
            built,
            world,
            hook,
            merchant,
        }
    }

    fn global(&self, id: &transpile::ir::SimId) -> i32 {
        self.world.globals[self.built.global(id)]
    }

    /// A roll to hit; what it was changed to.
    fn roll(&mut self, from: u32, to: u32) -> Option<i32> {
        self.world.hook_args = vec![2, from as i32, to as i32, 8, 50];
        self.world.hook_returns.clear();
        self.hook.call(&mut self.world, ROLL);
        self.world.hook_returns.get(&0).copied()
    }

    fn hit(&mut self, from: u32, to: u32) {
        self.world.hook_args = vec![to as i32, from as i32];
        self.hook.call(&mut self.world, HIT);
    }

    fn turn(&mut self, event: i32, who: u32) {
        self.world.hook_args = vec![event, who as i32, 0];
        self.hook.call(&mut self.world, TURN);
    }

    /// The merchant's combat procedure; whether it took the turn away.
    fn ask(&mut self, parameter: i32) -> bool {
        self.world.self_obj = helper();
        self.world.fixed_param = parameter;
        let before = self.world.calls_of("script_overrides").len();
        self.merchant.call(&mut self.world, "combat_p_proc");
        self.world.calls_of("script_overrides").len() > before
    }

    /// The merchant is struck by `from`.
    fn struck(&mut self, from: u32) {
        self.world.self_obj = helper();
        self.world.source_obj = from;
        self.merchant.call(&mut self.world, "damage_p_proc");
    }

    fn team(&self) -> i32 {
        self.world.teams.get(&helper()).copied().unwrap_or(99)
    }

    fn joined(&self) -> bool {
        self.world.attacks.contains(&(helper(), guard()))
    }
}

/// Whether the merchant joins once the guard has struck at the player.
fn joins(built: Built) -> bool {
    let mut fight = Fight::new(built);
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    assert_eq!(fight.joined(), fight.team() == 0);
    fight.joined()
}

#[test]
fn an_ally_helps_against_who_struck_first_and_goes_back() {
    let mut fight = Fight::new(world_of("", 1, ALLY, false));
    let own = fight.team();
    assert_ne!(own, 0);
    fight.ask(ASKED);
    assert!(!fight.joined(), "nobody has struck yet");
    fight.roll(guard(), DUDE);
    assert_eq!(fight.global(&striker_global()), guard() as i32);
    fight.ask(ASKED);
    assert!(fight.joined());
    assert_eq!(fight.team(), 0);
    assert!(!fight.ask(OWN_TURN), "it takes its turn");
    fight.turn(FIGHT_OVER, 0);
    for id in [striker_global(), doing_global(), acting_global()] {
        assert_eq!(fight.global(&id), 0);
    }
    fight.world.combat = false;
    let Fight {
        built,
        mut world,
        mut merchant,
        ..
    } = fight;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.teams.get(&helper()).copied().unwrap_or(99), own);
}

#[test]
fn assistance_and_tie_decide() {
    for (assistance, reaction, helps) in [
        (0, ALLY, false),
        (1, ALLY, true),
        (2, ALLY, true),
        (0, FRIEND, false),
        (1, FRIEND, false),
        (2, FRIEND, true),
    ] {
        let built = world_of("", assistance, reaction, false);
        let program = built.out.plan.programs.iter().any(|p| p.kind == "helpers");
        assert_eq!(program, helps, "assistance {assistance}, {reaction:?}");
        if helps {
            assert!(joins(built), "assistance {assistance}, {reaction:?}");
        }
    }
}

#[test]
fn a_layer_where_nobody_may_help_has_neither_program_nor_hooks() {
    for reaction in [None, Some(0), ENEMY] {
        let built = world_of("", 2, reaction, false);
        assert!(!built.has_global(&striker_global()));
        assert!(built.out.plan.programs.iter().all(|p| p.kind != "helpers"));
        assert!(built.out.plan.hooks.iter().all(|h| h.point != ROLL_HOOK));
    }
    let built = world_of("", 2, ALLY, false);
    for (point, procedure) in [(ROLL_HOOK, ROLL), (HIT_HOOK, HIT), (TURN_HOOK, TURN)] {
        assert!(
            built
                .out
                .plan
                .hooks
                .iter()
                .any(|h| h.point == point && h.procedure == procedure),
            "{point}"
        );
    }
}

#[test]
fn children_and_cowards_stay_out() {
    let child = build_with("", |s, _| {
        let race = key(0xABC);
        let merchant = s.actors.get_mut(&key(f::MERCHANT)).unwrap();
        merchant.race = Some(race.clone());
        merchant.ai = Some(AiData {
            confidence: 3,
            assistance: 2,
            ..AiData::default()
        });
        s.child_races.insert(race);
        let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
        town.relations.push(SourceRelation {
            other: key(f::PLAYER_FACTION),
            modifier: 0,
            reaction: ALLY,
        });
    });
    assert!(child.module.helpers.is_empty());
    let coward = build_with("", |s, _| {
        s.actors.get_mut(&key(f::MERCHANT)).unwrap().ai = Some(AiData {
            assistance: 2,
            ..AiData::default()
        });
        let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
        town.relations.push(SourceRelation {
            other: key(f::PLAYER_FACTION),
            modifier: 0,
            reaction: ALLY,
        });
    });
    assert!(coward.module.helpers.is_empty());
}

#[test]
fn scripts_make_and_unmake_helpers() {
    // (assistance of the record, script, helps afterwards)
    for (assistance, script, helps) in [
        (1, "SetAlly RtTownFaction PlayerFaction", true),
        (1, "SetAlly PlayerFaction RtTownFaction", true),
        (1, "SetAlly RtTownFaction PlayerFaction 1 1", false),
        (2, "SetAlly RtTownFaction PlayerFaction 1 1", true),
        (2, "SetEnemy RtTownFaction PlayerFaction 1 1", false),
        (2, "SetEnemy RtTownFaction PlayerFaction", false),
        // The freed captive: into the player's faction, and willing.
        (
            0,
            "SetActorValue Assistance 2\nAddToFaction PlayerFaction 1",
            true,
        ),
        (
            0,
            "AddToFaction PlayerFaction 1\nSetActorValue Assistance 0",
            false,
        ),
        (
            0,
            "SetActorValue Assistance 2\nAddToFaction PlayerFaction 1\n\
             RemoveFromFaction PlayerFaction",
            false,
        ),
    ] {
        let built = world_of(&format!("{script}\n"), assistance, None, false);
        let mut fight = Fight::new(built);
        fight.roll(guard(), DUDE);
        fight.ask(ASKED);
        assert!(!fight.joined(), "before: {script}");
        fight.world.combat = false;
        fight.built.tick(&mut fight.world, &mut fight.merchant);
        fight.world.attacks.clear();
        fight.world.combat = true;
        fight.ask(ASKED);
        assert_eq!(fight.joined(), helps, "assistance {assistance}: {script}");
    }
}

/// A faction a script puts the player in ties like his own while he is a
/// member: here the gang's, and the town's record says what it thinks of it.
#[test]
fn a_faction_he_joins_brings_its_friends() {
    let world = |script: &str, assistance: u8, reaction: Option<u32>| {
        build_with(script, |s, _| {
            s.actors.get_mut(&key(f::MERCHANT)).unwrap().ai = Some(AiData {
                aggression: 1,
                confidence: 3,
                assistance,
                ..AiData::default()
            });
            s.actors.get_mut(&key(f::GUARD)).unwrap().ai = Some(AiData {
                confidence: 3,
                ..AiData::default()
            });
            let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
            town.relations.push(SourceRelation {
                other: key(f::GANG_FACTION),
                modifier: 0,
                reaction,
            });
        })
    };
    const JOINS: &str = "player.AddToFaction RtGangFaction 0";
    const RANK: &str = "player.SetFactionRank RtGangFaction 0";
    const BOTH: &str = "player.AddToFaction RtGangFaction 0\nSetAlly RtTownFaction PlayerFaction";
    // (script, assistance, what the record says, helps afterwards)
    for (script, assistance, reaction, helps) in [
        (JOINS, 1, ALLY, true),
        (RANK, 1, ALLY, true),
        (JOINS, 1, FRIEND, false),
        (JOINS, 2, FRIEND, true),
        (
            "player.AddToFaction RtGangFaction 0\nplayer.RemoveFromFaction RtGangFaction",
            1,
            ALLY,
            false,
        ),
        (
            "player.AddToFaction RtGangFaction 0\nplayer.SetFactionRank RtGangFaction -1",
            1,
            ALLY,
            false,
        ),
        // An enemy of one of his factions helps him through none.
        (BOTH, 1, ALLY, true),
        (BOTH, 1, ENEMY, false),
        // What a script made of the two factions since.
        (
            "player.AddToFaction RtGangFaction 0\nSetAlly RtTownFaction RtGangFaction",
            1,
            ENEMY,
            true,
        ),
        (
            "player.AddToFaction RtGangFaction 0\nSetAlly RtTownFaction RtGangFaction 1 1",
            1,
            None,
            false,
        ),
        (
            "player.AddToFaction RtGangFaction 0\nSetEnemy RtTownFaction RtGangFaction",
            1,
            ALLY,
            false,
        ),
    ] {
        let built = world(&format!("{script}\n"), assistance, reaction);
        let case = format!("assistance {assistance}, {reaction:?}: {script}");
        let helpers = built.out.plan.programs.iter().any(|p| p.kind == "helpers");
        if !helpers {
            assert!(!helps, "nobody may help: {case}");
            continue;
        }
        let mut fight = Fight::new(built);
        fight.roll(guard(), DUDE);
        fight.ask(ASKED);
        assert!(!fight.joined(), "before: {case}");
        fight.world.combat = false;
        fight.built.tick(&mut fight.world, &mut fight.merchant);
        fight.world.attacks.clear();
        fight.world.combat = true;
        fight.ask(ASKED);
        assert_eq!(fight.joined(), helps, "{case}");
    }
}

/// The merchant guards the player by a package that names no place.
fn guarding(reaction: Option<u32>) -> Built {
    const PACKAGE: u32 = 0x0000_0D91;
    let never = "if RtResult == 7\nSetEnemy RtTownFaction PlayerFaction\nendif\n";
    build_with(never, |s, _| {
        let merchant = s.actors.get_mut(&key(f::MERCHANT)).unwrap();
        merchant.ai = Some(AiData {
            confidence: 3,
            ..AiData::default()
        });
        merchant.packages = vec![key(PACKAGE)];
        let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
        town.relations.push(SourceRelation {
            other: key(f::PLAYER_FACTION),
            modifier: 0,
            reaction,
        });
        s.packages.insert(
            key(PACKAGE),
            SourcePackage {
                editor_id: Some("RtGuardsHim".to_owned()),
                package_type: 14,
                flags: 0,
                behaviour_flags: 0,
                type_flags: 0,
                schedule: None,
                location: None,
                target: Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(transpile::cond::PLAYER_REF)),
                    value: 0,
                    count: 256,
                }),
                conditions: Vec::new(),
                events: Vec::new(),
                topic: None,
                patrol_repeats: None,
            },
        );
    })
}

/// Who guards the player is on his side, but no enemy is: not when the guard
/// begins, nor once a script makes it one, in a fight or out of it.
#[test]
fn an_enemy_who_guards_him_keeps_his_own_team() {
    for (record, word, sides) in [
        (None, hostility::SOURCE, true),
        (ALLY, hostility::SOURCE, true),
        (ENEMY, hostility::SOURCE, false),
        (ENEMY, hostility::NEUTRAL, true),
        (None, hostility::ENEMY, false),
        (ALLY, hostility::ENEMY, false),
    ] {
        let case = format!("record {record:?}, script {word}");
        let built = guarding(record);
        let relation = built.global(&rt::hostility_global(&key(f::TOWN_FACTION)));
        let (mut world, mut merchant) = built.run_merchant();
        let team = |w: &World| w.teams.get(&helper()).copied().unwrap_or(99);
        world.globals[relation] = word;
        world.teams.remove(&helper());
        built.tick(&mut world, &mut merchant);
        assert_eq!(team(&world) == 0, sides, "at joining: {case}");
        // Peace, then the word that makes enemies, in a fight.
        world.globals[relation] = hostility::NEUTRAL;
        built.tick(&mut world, &mut merchant);
        assert_eq!(team(&world), 0, "at peace: {case}");
        world.globals[relation] = hostility::ENEMY;
        world.combat = true;
        world.self_obj = helper();
        world.fixed_param = OWN_TURN;
        merchant.call(&mut world, "combat_p_proc");
        assert_ne!(team(&world), 0, "at its turn: {case}");
        // And out of it.
        world.combat = false;
        world.globals[relation] = hostility::NEUTRAL;
        built.tick(&mut world, &mut merchant);
        assert_eq!(team(&world), 0, "peace again: {case}");
        world.globals[relation] = hostility::ENEMY;
        built.tick(&mut world, &mut merchant);
        assert_ne!(team(&world), 0, "an enemy later: {case}");
    }
}

/// The day somebody last did a once-a-day package is not its assistance:
/// an ally (assistance 1) joins before the first time and after it, a friend
/// with assistance 1 never does.
#[test]
fn a_day_done_is_no_assistance() {
    const PACKAGE: u32 = 0x0000_0D90;
    let built = |tie| {
        build_with("SetActorValue Assistance 1\n", |s, _| {
            let merchant = s.actors.get_mut(&key(f::MERCHANT)).unwrap();
            merchant.ai = Some(AiData {
                aggression: 1,
                confidence: 3,
                assistance: 1,
                ..AiData::default()
            });
            merchant.packages = vec![key(PACKAGE)];
            let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
            town.relations.push(SourceRelation {
                other: key(f::PLAYER_FACTION),
                modifier: 0,
                reaction: tie,
            });
            s.packages.insert(
                key(PACKAGE),
                SourcePackage {
                    editor_id: Some("RtOnceADay".to_owned()),
                    package_type: 6,
                    flags: transpile::packages::ONCE_PER_DAY,
                    behaviour_flags: 0,
                    type_flags: 0,
                    schedule: None,
                    location: Some(SourceLocation {
                        location_type: 0,
                        form: Some(key(f::R_GUARD)),
                        value: 0,
                        radius: 0,
                    }),
                    target: None,
                    conditions: Vec::new(),
                    events: Vec::new(),
                    topic: None,
                    patrol_repeats: None,
                },
            );
        })
    };
    for (tie, helps) in [(ALLY, true), (FRIEND, false)] {
        for done in [0, 5] {
            let mut fight = Fight::new(built(tie));
            let day = transpile::packages::once_a_day_global(&key(f::MERCHANT), 0);
            let day = fight.built.global(&day);
            fight.world.globals[day] = done;
            fight.roll(guard(), DUDE);
            fight.ask(ASKED);
            assert_eq!(fight.joined(), helps, "{tie:?}, day {done}");
        }
    }
}

#[test]
fn an_assistance_a_script_sets_reads_back() {
    let built = world_of(
        "SetActorValue Assistance 1\nset RtResult to GetActorValue Assistance\n",
        2,
        ALLY,
        false,
    );
    let g = built.global(&rt::assistance_global(&key(f::MERCHANT)));
    let (mut world, mut merchant) = built.run_merchant();
    assert_eq!(world.globals[g], 2);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 1);
    assert_eq!(world.globals[built.result(1)], 1);
}

#[test]
fn nobody_helps_in_what_he_began() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(DUDE, guard());
    fight.roll(guard(), DUDE);
    assert_eq!(fight.global(&doing_global()), guard() as i32);
    fight.ask(ASKED);
    fight.ask(OWN_TURN);
    assert!(!fight.joined());
    // The next fight is another matter.
    fight.turn(FIGHT_OVER, 0);
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    assert!(fight.joined());
}

#[test]
fn a_blow_at_somebody_hostile_is_not_his_doing() {
    let mut fight = Fight::new(world_of("", 2, ALLY, true));
    let plan = fight.built.program("critter", f::GUARD);
    let mut locals = vec![0; plan.local_vars as usize];
    std::mem::swap(&mut fight.world.locals, &mut locals);
    fight.world.self_obj = guard();
    let mut raider = Instance::load(&plan.stem, fight.built.bytes(plan), &mut fight.world);
    fight.roll(DUDE, guard());
    assert_eq!(fight.global(&doing_global()), guard() as i32);
    fight.world.self_obj = guard();
    fight.world.fixed_param = OWN_TURN;
    raider.call(&mut fight.world, "combat_p_proc");
    assert_eq!(fight.global(&doing_global()), 0);
    std::mem::swap(&mut fight.world.locals, &mut locals);
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    assert!(fight.joined());
}

#[test]
fn who_attacks_on_sight_began_it() {
    let mut fight = Fight::new(world_of("", 2, ALLY, true));
    fight.world.combat = false;
    let plan = fight.built.program("critter", f::GUARD);
    let mut locals = vec![0; plan.local_vars as usize];
    std::mem::swap(&mut fight.world.locals, &mut locals);
    fight.world.self_obj = guard();
    let mut raider = Instance::load(&plan.stem, fight.built.bytes(plan), &mut fight.world);
    raider.call(&mut fight.world, "critter_p_proc");
    std::mem::swap(&mut fight.world.locals, &mut locals);
    assert!(fight.world.attacks.contains(&(guard(), DUDE)));
    // He is quicker: his own first blow does not make it his doing.
    fight.world.combat = true;
    fight.roll(DUDE, guard());
    assert_eq!(fight.global(&doing_global()), 0);
    fight.ask(ASKED);
    assert!(fight.joined());
}

#[test]
fn whom_a_script_sends_at_him_began_it() {
    let mut fight = Fight::new(world_of("StartCombat player\n", 2, ALLY, false));
    fight.world.combat = false;
    fight.built.tick(&mut fight.world, &mut fight.merchant);
    assert!(fight.world.attacks.contains(&(helper(), DUDE)));
    assert_eq!(fight.global(&striker_global()), helper() as i32);
    // Within a fight the one noted stays while it lives.
    for (alive, striker) in [(true, guard()), (false, helper())] {
        let mut fight = Fight::new(world_of("StartCombat player\n", 2, ALLY, false));
        fight.roll(guard(), DUDE);
        fight.world.objects.get_mut(&guard()).unwrap().damage = i32::from(!alive);
        fight.built.tick(&mut fight.world, &mut fight.merchant);
        assert_eq!(fight.global(&striker_global()), striker as i32);
    }
    // One of the player's own side is no striker.
    let mut fight = Fight::new(world_of("StartCombat player\n", 2, ALLY, false));
    fight.world.teams.insert(helper(), 0);
    fight.built.tick(&mut fight.world, &mut fight.merchant);
    assert_eq!(fight.global(&striker_global()), 0);
}

/// The hexes of the merchant, the player and the guard, `n` rows apart.
fn stand(fight: &mut Fight, player: i32, striker: i32) {
    let own = fight.world.objects[&helper()].hex;
    for (who, rows) in [(DUDE, player), (guard(), striker)] {
        fight.world.objects.get_mut(&who).unwrap().hex = own + 200 * rows;
    }
}

#[test]
fn it_comes_to_him_or_to_the_striker_not_from_far() {
    // (rows to the player, to the striker, helps)
    for (player, striker, helps) in [
        (REACH - 2, REACH + 6, true),
        (REACH + 6, REACH - 2, true),
        (REACH, REACH + 6, true),
        (REACH + 1, REACH + 1, false),
    ] {
        let mut fight = Fight::new(world_of("", 2, ALLY, false));
        stand(&mut fight, player, striker);
        fight.roll(guard(), DUDE);
        fight.ask(ASKED);
        assert_eq!(fight.joined(), helps, "{player} {striker}");
    }
}

#[test]
fn it_looks_round_and_must_see_one_of_them() {
    for (unseen, helps) in [
        (vec![], true),
        (vec![DUDE], true),
        (vec![guard()], true),
        (vec![DUDE, guard()], false),
    ] {
        let mut fight = Fight::new(world_of("", 2, ALLY, false));
        // On two sides of it, so that the look tells who is meant.
        stand(&mut fight, 5, -7);
        let own = fight.world.objects[&helper()].hex;
        let way = |who: u32| direction(own, fight.world.objects[&who].hex);
        let (him, striker) = (way(DUDE), way(guard()));
        assert_ne!(him, striker);
        fight.world.unseen = unseen.iter().map(|who| (helper(), *who)).collect();
        fight.ask(ASKED);
        assert!(fight.world.turned.is_empty(), "nothing to look for");
        fight.roll(guard(), DUDE);
        fight.ask(ASKED);
        assert_eq!(fight.joined(), helps, "{unseen:?}");
        assert_eq!(fight.world.turned, [(helper(), him), (helper(), striker)]);
        if helps {
            // Each of its turns begins with its face to the striker.
            fight.world.turned.clear();
            assert!(!fight.ask(OWN_TURN));
            assert_eq!(fight.world.turned, [(helper(), striker)]);
        }
    }
}

#[test]
fn a_dead_striker_calls_nobody() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.world.objects.get_mut(&guard()).unwrap().damage = 1;
    fight.ask(ASKED);
    assert!(!fight.joined());
    // Another one strikes: that is the striker now.
    fight.roll(777, DUDE);
    assert_eq!(fight.global(&striker_global()), 777);
}

#[test]
fn a_helper_without_an_enemy_left_does_nothing() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    assert!(!fight.ask(OWN_TURN));
    fight.world.objects.get_mut(&guard()).unwrap().damage = 1;
    assert!(fight.ask(OWN_TURN), "its turn is taken away");
    assert_eq!(fight.team(), 0, "so that the fight can end by itself");
}

#[test]
fn a_stray_shot_ends_the_help_without_a_quarrel() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    fight.struck(DUDE);
    assert_eq!(fight.team(), 0, "no quarrel within one team");
    assert_eq!(fight.global(&doing_global()), 0);
    assert!(fight.ask(OWN_TURN));
    fight.struck(guard());
    assert!(!fight.ask(OWN_TURN), "it defends itself");
}

/// The merchant helps on the player's team, a comrade of his has stayed on
/// their own, 101; the guard, the striker, is on 100.
fn split() -> Fight {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.world.teams.insert(helper(), 101);
    fight.world.teams.insert(COMRADE, 101);
    fight.world.teams.insert(guard(), 100);
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    assert_eq!(fight.team(), 0);
    fight
}

const COMRADE: u32 = 888;

#[test]
fn a_stray_shot_among_comrades_starts_no_quarrel() {
    let team = |f: &Fight, who: u32| f.world.teams[&who];
    // The helper's at the comrade: on the comrade's team for the blow, also
    // when the burst hits the striker before or after.
    for order in [
        vec![COMRADE],
        vec![guard(), COMRADE],
        vec![COMRADE, guard()],
    ] {
        let mut fight = split();
        fight.turn(START, helper());
        fight.ask(OWN_TURN);
        fight.roll(helper(), guard());
        for who in &order {
            fight.hit(helper(), *who);
        }
        assert_eq!(fight.team(), 101, "{order:?}");
        fight.roll(helper(), guard());
        assert_ne!(fight.team(), 101, "his own back at the next shot");
        fight.turn(END, helper());
        assert_eq!(fight.team(), 0);
    }
    // The comrade's at the helper, who goes on helping, and at the player.
    for victim in [helper(), DUDE] {
        let mut fight = split();
        fight.world.teams.insert(DUDE, 0);
        fight.roll(COMRADE, guard());
        fight.hit(COMRADE, victim);
        assert_eq!(team(&fight, COMRADE), 0);
        if victim == helper() {
            fight.struck(COMRADE);
        }
        fight.turn(END, COMRADE);
        assert_eq!(team(&fight, COMRADE), 101);
        assert!(!fight.ask(OWN_TURN), "he has his turn");
    }
}

#[test]
fn a_stray_shot_of_his_own_starts_no_quarrel_either() {
    let his = |f: &Fight| f.world.teams[&DUDE];
    let stray = || {
        let mut fight = split();
        fight.world.teams.insert(DUDE, 0);
        fight.roll(DUDE, guard());
        fight.hit(DUDE, COMRADE);
        assert_eq!(his(&fight), 101, "one of the victim's for the blow");
        fight
    };
    // Back at his next shot, at the end of his turn, and when he saves in
    // between: a game loaded enters the map, and only then turns go on.
    let mut fight = stray();
    fight.roll(DUDE, guard());
    assert_eq!(his(&fight), 0);
    for saved in [false, true] {
        let mut fight = stray();
        if saved {
            fight.hook.call(&mut fight.world, "map_enter_p_proc");
        }
        fight.turn(END, DUDE);
        assert_eq!(his(&fight), 0, "{saved}");
    }
}

#[test]
fn what_is_aimed_or_the_strikers_kind_is_no_stray_shot() {
    let unchanged = |from: u32, aimed: u32, hit: u32| {
        let mut fight = split();
        fight.world.teams.insert(999, 100);
        fight.world.teams.insert(DUDE, 0);
        let before = fight.world.teams.clone();
        fight.roll(from, aimed);
        fight.hit(from, hit);
        assert_eq!(fight.world.teams, before, "{from} {aimed} {hit}");
    };
    unchanged(COMRADE, helper(), helper());
    unchanged(guard(), DUDE, COMRADE);
    unchanged(COMRADE, guard(), 999);
    unchanged(DUDE, COMRADE, COMRADE);
    // Nobody has struck at him yet: the engine's own rules.
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.world.teams.insert(COMRADE, 101);
    fight.roll(COMRADE, guard());
    fight.hit(COMRADE, helper());
    assert_eq!(fight.world.teams[&COMRADE], 101);
}

#[test]
fn a_blow_meant_for_a_helper_makes_it_its_own_again() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    let own = fight.team();
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    fight.roll(DUDE, helper());
    assert_eq!(fight.global(&doing_global()), helper() as i32);
    fight.struck(DUDE);
    assert!(!fight.ask(OWN_TURN), "it defends itself");
    assert_eq!(fight.team(), own);
    fight.ask(OWN_TURN);
    assert_eq!(fight.team(), own, "and does not help again");
}

#[test]
fn a_kill_of_a_helper_is_not_his() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    fight.turn(START, helper());
    fight.ask(OWN_TURN);
    assert_eq!(fight.global(&acting_global()), helper() as i32);
    fight.hit(helper(), DUDE);
    assert_eq!(fight.team(), 0, "a stray at a friend starts nothing");
    fight.hit(helper(), guard());
    assert_eq!(fight.team(), TEAM);
    fight.turn(END, helper());
    assert_eq!(fight.team(), 0);
    assert_eq!(fight.global(&acting_global()), 0);
    // Not its turn: nothing changes the teams.
    fight.hit(guard(), DUDE);
    assert_eq!(fight.team(), 0);
}

#[test]
fn a_helper_leaves_strangers_alone() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.ask(ASKED);
    fight.ask(OWN_TURN);
    assert_eq!(fight.roll(helper(), guard()), None);
    assert_eq!(fight.roll(helper(), 777), Some(1), "a miss");
    assert_eq!(fight.global(&doing_global()), 0);
    // Of the striker's own team: in it too.
    let team = fight.world.teams.get(&guard()).copied().unwrap_or(101);
    fight.world.teams.insert(guard(), team);
    fight.world.teams.insert(777, team);
    assert_eq!(fight.roll(helper(), 777), None);
}

#[test]
fn a_map_entered_begins_with_nothing() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.roll(guard(), DUDE);
    fight.hook.call(&mut fight.world, "map_enter_p_proc");
    assert_eq!(fight.global(&striker_global()), 0);
}

/// Instructions one procedure runs.
fn cost(program: &mut Instance, world: &mut World, name: &str) -> usize {
    let index = program
        .vm
        .program
        .find_procedure(name.as_bytes(), true)
        .unwrap();
    program.vm.prepare_host_call(index, true).unwrap();
    let mut steps = 0;
    while matches!(program.vm.run(world, 1), Ok(RunOutcome::Budget)) {
        steps += 1;
        assert!(steps < 10_000);
    }
    steps
}

#[test]
fn a_fight_nobody_helps_in_costs_next_to_nothing() {
    let mut fight = Fight::new(world_of("", 2, ALLY, false));
    fight.world.hook_args = vec![START, guard() as i32, 0];
    let start = cost(&mut fight.hook, &mut fight.world, TURN);
    fight.world.hook_args = vec![END, guard() as i32, 0];
    let end = cost(&mut fight.hook, &mut fight.world, TURN);
    fight.world.self_obj = helper();
    fight.world.fixed_param = ASKED;
    let idle = cost(&mut fight.merchant, &mut fight.world, "combat_p_proc");
    fight.world.hook_args = vec![2, guard() as i32, DUDE as i32, 8, 50];
    let roll = cost(&mut fight.hook, &mut fight.world, ROLL);
    fight.world.fixed_param = ASKED;
    let join = cost(&mut fight.merchant, &mut fight.world, "combat_p_proc");
    println!("turn start {start}, end {end}, asked in vain {idle}, roll {roll}, joining {join}");
    assert!(start < 60 && end < 80 && idle < 120 && roll < 150 && join < 400);
}
