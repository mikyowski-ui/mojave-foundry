//! Runtime factions, perks and equipment (contracts 11.11): membership
//! globals written by `AddToFaction`, `SetFactionRank` and
//! `RemoveFromFaction` and read by `GetInFaction` and `GetFactionRank`;
//! faction hostility from `SetEnemy` and `SetAlly` acting in the critter
//! program; per-perk globals; `GetEquipped` of an item and of a form
//! list. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{DUDE, build, build_with, f, key, object};
use transpile::ir::AiData;
use transpile::runtime_state::{self as rt, hostility};
use transpile::source::SourceRelation;

#[test]
fn player_membership_is_written_and_read() {
    let built = build(
        "player.AddToFaction RtGangFaction 2\n\
         set RtResult to player.GetInFaction RtGangFaction\n\
         set RtResult2 to player.GetFactionRank RtGangFaction\n",
    );
    let g = built.global(&rt::player_member_global(&key(f::GANG_FACTION)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 3, "rank 2 is stored as 3");
    assert_eq!(world.globals[built.result(1)], 1);
    assert_eq!(world.globals[built.result(2)], 2);

    let removed = build(
        "player.AddToFaction RtGangFaction 0\n\
         player.RemoveFromFaction RtGangFaction\n\
         set RtResult to player.GetInFaction RtGangFaction\n\
         set RtResult2 to player.GetFactionRank RtGangFaction\n",
    );
    let (mut world, mut merchant) = removed.run_merchant();
    removed.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[removed.result(1)], 0);
    assert_eq!(world.globals[removed.result(2)], -1);
}

#[test]
fn an_actor_membership_starts_from_its_record_and_switches_team() {
    let built = build(
        "set RtResult to GetFactionRank RtTownFaction\n\
         RemoveFromFaction RtTownFaction\n\
         AddToFaction RtGangFaction 1\n\
         set RtResult2 to GetInFaction RtTownFaction\n",
    );
    let town = built
        .module
        .runtime
        .ordinal(&key(f::TOWN_FACTION))
        .expect("a runtime faction");
    let g = built.global(&rt::actor_member_global(&key(f::MERCHANT), town));
    // The record's rank 1, stored as 2.
    assert_eq!(built.module.globals_in_allocation_order()[g].initial, 2);
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1);
    assert_eq!(world.globals[built.result(2)], 0);
    let gang = built
        .module
        .runtime
        .ordinal(&key(f::GANG_FACTION))
        .expect("a runtime faction");
    let g = built.global(&rt::actor_member_global(&key(f::MERCHANT), gang));
    assert_eq!(world.globals[g], 2);
    if let Some(team) = built
        .module
        .teams
        .iter()
        .position(|t| *t == key(f::GANG_FACTION))
    {
        assert_eq!(
            world.teams.get(&object(f::R_MERCHANT)),
            Some(&(transpile::packages::TEAM_BASE + team as i32))
        );
    }
    // A reference no script changes reads its record.
    let other = build("set RtResult to RtGuardRef.GetInFaction RtGangFaction\n");
    let (mut world, mut merchant) = other.run_merchant();
    other.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[other.result(1)], 1);
}

#[test]
fn set_enemy_with_the_player_makes_members_attack() {
    let built = build(
        "if RtResult == 0\n\
         SetEnemy RtTownFaction PlayerFaction\n\
         set RtResult to 1\n\
         endif\n",
    );
    let g = built.global(&rt::hostility_global(&key(f::TOWN_FACTION)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], hostility::ENEMY);
    built.tick(&mut world, &mut merchant);
    assert!(
        world.attacks.contains(&(object(f::R_MERCHANT), DUDE)),
        "{:?}",
        world.attacks
    );

    let ally = build("SetAlly PlayerFaction RtTownFaction\n");
    let g = ally.global(&rt::hostility_global(&key(f::TOWN_FACTION)));
    let (mut world, mut merchant) = ally.run_merchant();
    ally.tick(&mut world, &mut merchant);
    ally.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], hostility::ALLY);
    assert!(world.attacks.is_empty());

    // Between two other factions: a reported fallback, no global.
    let other = build("SetEnemy RtTownFaction RtGangFaction\n");
    assert!(!other.has_global(&rt::hostility_global(&key(f::GANG_FACTION))));
    assert!(
        other
            .fallbacks()
            .iter()
            .any(|r| r.contains("SetEnemy between"))
    );
}

#[test]
fn set_enemy_with_the_neutral_flag_makes_peace() {
    // Each order of the factions, with the town's own flag set: no attack,
    // also after an earlier enmity.
    for peace in [
        "SetEnemy RtTownFaction PlayerFaction 1 1",
        "SetEnemy RtTownFaction PlayerFaction 1 0",
        "SetEnemy PlayerFaction RtTownFaction 0 1",
    ] {
        let built = build(&format!("SetEnemy RtTownFaction PlayerFaction\n{peace}\n"));
        let g = built.global(&rt::hostility_global(&key(f::TOWN_FACTION)));
        let (mut world, mut merchant) = built.run_merchant();
        built.tick(&mut world, &mut merchant);
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[g], hostility::NEUTRAL, "{peace}");
        assert!(world.attacks.is_empty(), "{peace}: {:?}", world.attacks);
    }
    // Only the player's flag set: the town is an enemy still.
    let built = build("SetEnemy RtTownFaction PlayerFaction 0 1\n");
    let g = built.global(&rt::hostility_global(&key(f::TOWN_FACTION)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], hostility::ENEMY);
}

#[test]
fn neutral_stops_an_enemy_but_not_a_very_aggressive_member() {
    // (aggression, an enemy of the player's faction by its records, script,
    // attacks afterwards)
    let neutral = "SetEnemy RtTownFaction PlayerFaction 1 1\n";
    let ally = "SetAlly RtTownFaction PlayerFaction\n";
    for (aggression, enemy, script, attacks) in [
        (1, true, neutral, false),
        (2, false, neutral, true),
        (2, true, neutral, true),
        (2, false, ally, false),
    ] {
        let built = build_with(script, |source, _| {
            let merchant = source.actors.get_mut(&key(f::MERCHANT)).unwrap();
            merchant.ai = Some(AiData {
                aggression,
                ..AiData::default()
            });
            if enemy {
                let town = source.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
                town.relations.push(SourceRelation {
                    other: key(f::PLAYER_FACTION),
                    modifier: 0,
                    reaction: Some(1),
                });
            }
        });
        let (mut world, mut merchant) = built.run_merchant();
        built.tick(&mut world, &mut merchant);
        world.attacks.clear();
        built.tick(&mut world, &mut merchant);
        assert_eq!(
            !world.attacks.is_empty(),
            attacks,
            "aggression {aggression}, enemy {enemy}, {script}"
        );
    }
}

#[test]
fn perks_are_per_perk_globals_of_the_player() {
    let built = build(
        "player.AddPerk RtPerk\n\
         set RtResult to player.HasPerk RtPerk\n\
         set RtResult2 to HasPerk RtPerk\n",
    );
    let g = built.global(&rt::perk_global(&key(f::PERK)));
    assert_eq!(
        built.module.globals[&rt::perk_global(&key(f::PERK))].name,
        "PERK_RTPERK"
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 1);
    assert_eq!(world.globals[built.result(1)], 1);
    // On the merchant itself: no perks for critters.
    assert_eq!(world.globals[built.result(2)], 0);
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.contains("HasPerk of an actor other"))
    );

    let removed = build(
        "player.AddPerk RtPerk\n\
         player.RemovePerk RtPerk\n\
         set RtResult to player.HasPerk RtPerk\n",
    );
    let (mut world, mut merchant) = removed.run_merchant();
    removed.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[removed.result(1)], 0);
}

#[test]
fn get_equipped_reads_armour_and_hands() {
    let built = build(
        "set RtResult to player.GetEquipped RtArmor\n\
         set RtResult2 to player.GetEquipped RtAllGear\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0);
    assert_eq!(world.globals[built.result(2)], 0);
    // A pistol in the right hand: a member of the nested list.
    world.equip(DUDE, 1, f::PISTOL);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0);
    assert_eq!(world.globals[built.result(2)], 1);
    // The armour worn.
    world.equip(DUDE, 0, f::ARMOR);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1);
    let words: Vec<i32> = world
        .calls_of("critter_inven_obj")
        .iter()
        .map(|a| a[1])
        .collect();
    assert!(words.contains(&0) && words.contains(&1) && words.contains(&2));
    assert_eq!(
        built.module.runtime.lists[&key(f::GUN_LIST_NESTED)],
        vec![key(f::ARMOR), key(f::RIFLE), key(f::PISTOL)]
    );
}

/// "Very aggressive" by a script attacks a stranger, but neither a friend nor
/// an ally; "frenzied" attacks anybody.
#[test]
fn very_aggressive_spares_a_friend() {
    let enemy = "SetEnemy RtTownFaction PlayerFaction\n";
    let joins = "player.AddToFaction RtGangFaction 0\n";
    // (what the record says of the player, and of the gang; the aggression;
    // what else the script does; attacks)
    for (his, gang, aggression, also, attacks) in [
        (None, None, 2, "", true),
        (Some(3), None, 2, "", false),
        (Some(2), None, 2, "", false),
        (Some(3), None, 3, "", true),
        (Some(1), None, 2, "", true),
        (Some(3), None, 2, enemy, true),
        (None, Some(2), 2, "", true),
        (None, Some(2), 2, joins, false),
    ] {
        let script = format!("SetActorValue Aggression {aggression}\n{also}");
        let built = build_with(&script, |source, _| {
            let town = source.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
            for (other, reaction) in [(f::PLAYER_FACTION, his), (f::GANG_FACTION, gang)] {
                town.relations.push(SourceRelation {
                    other: key(other),
                    modifier: 0,
                    reaction,
                });
            }
        });
        let (mut world, mut merchant) = built.run_merchant();
        built.tick(&mut world, &mut merchant);
        world.attacks.clear();
        built.tick(&mut world, &mut merchant);
        assert_eq!(
            !world.attacks.is_empty(),
            attacks,
            "player {his:?}, gang {gang:?}, aggression {aggression}, {also}"
        );
    }
}

#[test]
fn aggression_a_script_sets_drives_hostility() {
    let built = build(
        "if RtResult == 0\n\
         SetActorValue Aggression 2\n\
         set RtResult to GetActorValue Aggression\n\
         endif\n\
         RestoreActorValue LeftAttackCondition 100\n",
    );
    let g = built.global(&rt::aggression_global(&key(f::MERCHANT)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 2);
    assert_eq!(world.globals[built.result(1)], 2);
    built.tick(&mut world, &mut merchant);
    assert!(world.attacks.contains(&(object(f::R_MERCHANT), DUDE)));
    assert_eq!(
        world.calls_of("mod_critter_heal_injury").last(),
        Some(&vec![object(f::R_MERCHANT) as i32, 0x10]),
        "restoring a condition heals that limb"
    );
}
