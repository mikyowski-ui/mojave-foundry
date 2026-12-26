//! People whose factions are enemies fight each other (contracts 14.143):
//! who begins, who joins, whom one turns to, who stays out, and when it
//! ends. Synthetic data, run in the VM: the merchant is of the town, the
//! guard of the gang.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, f, key, object};
use transpile::enemies::{SLOTS, met_global, others_global, seat_global};
use transpile::helpers::{ROLL, TURN};
use transpile::ir::AiData;
use transpile::source::{SourceLocation, SourcePackage, SourceRelation};

const ASKED: i32 = 5;
const OWN_TURN: i32 = 4;
const END: i32 = 0;
const FIGHT_OVER: i32 = -2;
const ENEMY: Option<u32> = Some(1);
/// A second one of the gang, and one of nobody's.
const SECOND: u32 = 777;

fn me() -> u32 {
    object(f::R_MERCHANT)
}

fn foe() -> u32 {
    object(f::R_GUARD)
}

/// The town and the gang with `reaction`, the merchant with `aggression`
/// and a package of `flags`.
fn world_of(script: &str, aggression: u8, reaction: Option<u32>, flags: u32) -> Built {
    const PACKAGE: u32 = 0x0000_0D91;
    build_with(script, |s, _| {
        let merchant = s.actors.get_mut(&key(f::MERCHANT)).unwrap();
        merchant.ai = Some(AiData {
            aggression,
            confidence: 3,
            ..AiData::default()
        });
        merchant.factions = vec![(key(f::TOWN_FACTION), 0)];
        merchant.packages = vec![key(PACKAGE)];
        let guard = s.actors.get_mut(&key(f::GUARD)).unwrap();
        guard.ai = Some(AiData {
            aggression: 0,
            confidence: 3,
            ..AiData::default()
        });
        guard.factions = vec![(key(f::GANG_FACTION), 0)];
        // The gang's word alone: either side's is enough.
        let gang = s.factions.get_mut(&key(f::GANG_FACTION)).unwrap();
        gang.relations.clear();
        gang.relations.push(SourceRelation {
            other: key(f::TOWN_FACTION),
            modifier: 0,
            reaction,
        });
        s.packages.insert(
            key(PACKAGE),
            SourcePackage {
                editor_id: Some("RtStand".to_owned()),
                package_type: 6,
                flags,
                behaviour_flags: 0,
                type_flags: 0,
                schedule: None,
                location: Some(SourceLocation {
                    location_type: 0,
                    form: Some(key(f::R_MERCHANT)),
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
}

struct Scene {
    built: Built,
    world: World,
    hook: Instance,
    merchant: Instance,
}

impl Scene {
    /// The merchant at its place; the player 6 rows off, the guard 4.
    fn new(built: Built) -> Self {
        let (mut world, merchant) = built.run_merchant();
        let plan = built
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "helpers")
            .expect("the program of a fight");
        let hook = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        world.attacks.clear();
        world.teams.insert(me(), 110);
        world.teams.insert(foe(), 111);
        let mut scene = Self {
            built,
            world,
            hook,
            merchant,
        };
        scene.stand(DUDE, 6);
        scene.stand(foe(), 4);
        scene.sit(foe(), 0);
        scene
    }

    fn global(&self, id: &transpile::ir::SimId) -> i32 {
        self.world.globals[self.built.global(id)]
    }

    fn stand(&mut self, who: u32, rows: i32) {
        let own = self.world.objects[&me()].hex;
        self.world.objects.get_mut(&who).unwrap().hex = own + 200 * rows;
    }

    fn list(&self, faction: u32) -> usize {
        let lists = &self.built.module.enemies.lists;
        lists.iter().position(|l| *l == key(faction)).unwrap()
    }

    /// `who` sits in the gang's list.
    fn sit(&mut self, who: u32, seat: usize) {
        let g = self
            .built
            .global(&seat_global(self.list(f::GANG_FACTION), seat));
        self.world.globals[g] = who as i32;
    }

    fn tick(&mut self) {
        self.world.combat = false;
        self.built.tick(&mut self.world, &mut self.merchant);
    }

    fn ask(&mut self, parameter: i32) {
        self.world.combat = true;
        self.world.self_obj = me();
        self.world.fixed_param = parameter;
        self.world.calls.clear();
        self.world.turned.clear();
        self.merchant.call(&mut self.world, "combat_p_proc");
    }

    fn struck(&mut self, from: u32) {
        self.world.self_obj = me();
        self.world.source_obj = from;
        self.merchant.call(&mut self.world, "damage_p_proc");
    }

    fn turn(&mut self, event: i32, who: u32) -> Option<i32> {
        self.world.hook_args = vec![event, who as i32, 0];
        self.world.hook_returns.clear();
        self.hook.call(&mut self.world, TURN);
        self.world.hook_returns.get(&0).copied()
    }

    fn attacks(&self, whom: u32) -> bool {
        self.world.attacks.contains(&(me(), whom))
    }

    /// The teams the merchant was put on in the last procedure, in order.
    fn teams(&self) -> Vec<i32> {
        self.world
            .calls_of("critter_add_trait")
            .iter()
            .filter(|ops| ops[0] == me() as i32 && ops[2] == 6)
            .map(|ops| ops[3])
            .collect()
    }
}

#[test]
fn who_sees_an_enemy_near_the_player_begins() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.tick();
    assert!(s.attacks(foe()));
    assert!(!s.attacks(DUDE));
    assert_eq!(s.global(&others_global()), 1);
}

#[test]
fn it_has_one_seat_in_its_own_list_and_keeps_it() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    let own = s.list(f::TOWN_FACTION);
    let seats =
        |s: &Scene| -> Vec<i32> { (0..SLOTS).map(|n| s.global(&seat_global(own, n))).collect() };
    s.tick();
    let first = seats(&s);
    assert_eq!(first.iter().filter(|v| **v == me() as i32).count(), 1);
    s.tick();
    s.ask(OWN_TURN);
    assert_eq!(seats(&s), first);
}

#[test]
fn the_nearer_to_him_takes_the_seat_of_the_farthest() {
    // (rows to him, to the guard, whether it sits)
    for (him, guard, seated) in [(2, 22, true), (30, 35, false)] {
        let mut s = Scene::new(world_of("", 1, ENEMY, 0));
        let own = s.list(f::TOWN_FACTION);
        // Every seat is the guard's.
        for seat in 0..SLOTS {
            let g = s.built.global(&seat_global(own, seat));
            s.world.globals[g] = foe() as i32;
        }
        s.stand(DUDE, him);
        s.stand(foe(), guard);
        s.world.unseen.insert((me(), foe()));
        s.tick();
        let sits = (0..SLOTS).any(|n| s.global(&seat_global(own, n)) == me() as i32);
        assert_eq!(sits, seated, "{him} {guard}");
    }
}

#[test]
fn it_begins_only_where_it_sees_the_enemy_and_one_of_them_meets_him() {
    let all = [(me(), DUDE), (DUDE, me()), (foe(), DUDE), (DUDE, foe())];
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.world.unseen = all.into_iter().collect();
    s.tick();
    assert!(!s.attacks(foe()), "far from him both go on");
    assert_eq!(s.global(&others_global()), 0);
    for one in all {
        let mut s = Scene::new(world_of("", 1, ENEMY, 0));
        s.world.unseen = all.into_iter().filter(|p| *p != one).collect();
        s.tick();
        assert!(s.attacks(foe()), "{one:?}");
    }
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.world.unseen.insert((me(), foe()));
    s.tick();
    assert!(!s.attacks(foe()), "through a wall");
}

#[test]
fn a_nearer_one_behind_a_wall_hides_nobody() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.sit(DUDE, 1);
    s.stand(DUDE, 2);
    s.world.teams.insert(DUDE, 111);
    s.world.unseen.insert((me(), DUDE));
    s.tick();
    assert!(s.attacks(foe()));
    s.world.attacks.clear();
    s.ask(ASKED);
    assert!(s.attacks(foe()));
}

#[test]
fn the_dead_the_hidden_and_those_on_another_floor_are_nobody() {
    for case in 0..3 {
        let mut s = Scene::new(world_of("", 1, ENEMY, 0));
        match case {
            0 => s.world.objects.get_mut(&foe()).unwrap().damage = 1,
            1 => {
                s.world.hidden.insert(foe());
            }
            _ => s.world.objects.get_mut(&foe()).unwrap().elevation = 1,
        }
        s.tick();
        s.ask(ASKED);
        assert!(!s.attacks(foe()), "case {case}");
    }
}

#[test]
fn a_package_that_holds_back_neither_begins_nor_joins() {
    for (flags, fights) in [
        (0, true),
        (0x0040_0000, false),
        (0x0800_0000, false),
        (0x1000_0000, true),
        (0x0200_0000 | 0x0400_0000, true),
    ] {
        let mut s = Scene::new(world_of("", 1, ENEMY, flags));
        // The first tick chooses the package.
        s.world.unseen.insert((me(), foe()));
        s.tick();
        s.world.unseen.clear();
        s.tick();
        assert_eq!(s.attacks(foe()), fights, "{flags:x} begins");
        s.world.attacks.clear();
        s.ask(ASKED);
        assert_eq!(s.attacks(foe()), fights, "{flags:x} joins");
    }
}

/// Contracts 14.200: "no combat alert" gives way to a script that makes its
/// owner very aggressive, "defensive combat" does not, nor does a record's
/// own aggression count for such a script.
#[test]
fn a_script_that_makes_one_very_aggressive_outweighs_no_combat_alert() {
    const DEFENSIVE: u32 = 0x0040_0000;
    const NO_ALERT: u32 = 0x0800_0000;
    for (record, value, flags, fights) in [
        (1, 2, NO_ALERT, true),
        (0, 3, NO_ALERT, true),
        (1, 1, NO_ALERT, false),
        (1, 0, NO_ALERT, false),
        (2, 2, NO_ALERT, false),
        (1, 2, NO_ALERT | DEFENSIVE, false),
        (1, 2, DEFENSIVE, false),
    ] {
        let script = format!("SetActorValue Aggression {value}\n");
        let mut s = Scene::new(world_of(&script, record, ENEMY, flags));
        // The first tick chooses the package and runs the script.
        s.world.unseen.insert((me(), foe()));
        s.tick();
        s.world.unseen.clear();
        s.world.attacks.clear();
        s.ask(ASKED);
        let what = format!("{record} to {value}, {flags:x}");
        assert_eq!(s.attacks(foe()), fights, "{what} joins");
        s.world.attacks.clear();
        s.tick();
        assert_eq!(s.attacks(foe()), fights, "{what} begins");
    }
}

#[test]
fn whoever_travels_with_the_player_leaves_it_to_him() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.world.party.insert(me());
    s.tick();
    s.ask(ASKED);
    assert!(!s.attacks(foe()));
    // His enemies find him all the same.
    let own = s.list(f::TOWN_FACTION);
    assert!((0..SLOTS).any(|n| s.global(&seat_global(own, n)) == me() as i32));
    s.world.party.clear();
    s.tick();
    assert!(s.attacks(foe()));
}

#[test]
fn scripts_set_aggression_and_relations_while_the_game_runs() {
    for (aggression, reaction, script, before, after) in [
        (0, ENEMY, "SetActorValue Aggression 1", false, true),
        (1, ENEMY, "SetActorValue Aggression 0", true, false),
        (1, None, "SetEnemy RtTownFaction RtGangFaction", false, true),
        (1, ENEMY, "SetAlly RtGangFaction RtTownFaction", true, false),
        (
            1,
            ENEMY,
            "SetEnemy RtTownFaction RtGangFaction 1 1",
            true,
            false,
        ),
    ] {
        let mut s = Scene::new(world_of(&format!("{script}\n"), aggression, reaction, 0));
        s.ask(ASKED);
        assert_eq!(s.attacks(foe()), before, "before {script}");
        s.world.unseen.insert((me(), foe()));
        s.tick();
        s.world.unseen.clear();
        s.world.attacks.clear();
        s.ask(ASKED);
        assert_eq!(s.attacks(foe()), after, "after {script}");
    }
}

#[test]
fn at_its_turn_it_turns_to_a_clearly_nearer_enemy() {
    // (rows to the present one, to the other, whether it changes)
    for (present, other, changes) in [(8, 2, true), (4, 2, false), (2, 8, false)] {
        let mut s = Scene::new(world_of("", 1, ENEMY, 0));
        s.struck(DUDE);
        s.ask(OWN_TURN);
        assert!(s.teams().is_empty(), "who struck it comes first");
        s.stand(DUDE, present);
        s.stand(foe(), other);
        s.ask(OWN_TURN);
        let teams: &[i32] = if changes { &[0, 110] } else { &[] };
        assert_eq!(s.teams(), teams, "{present} {other}");
        assert_eq!(s.world.teams[&me()], 110);
        // Once: the next turn finds nothing to change.
        s.ask(OWN_TURN);
        assert!(s.teams().is_empty());
    }
}

#[test]
fn a_shot_meant_for_another_makes_nobody_its_opponent() {
    for (aimed, keeps) in [(me(), true), (SECOND, false)] {
        let mut s = Scene::new(world_of("", 1, ENEMY, 0));
        s.stand(DUDE, 8);
        s.stand(foe(), 2);
        s.world.hook_args = vec![2, DUDE as i32, aimed as i32, 8, 50];
        s.hook.call(&mut s.world, ROLL);
        s.struck(DUDE);
        s.world.turned.clear();
        s.ask(OWN_TURN);
        assert_eq!(s.world.turned.is_empty(), keeps, "{aimed:x}");
    }
}

#[test]
fn an_enemy_it_does_not_see_after_the_turn_changes_nothing() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.struck(DUDE);
    s.ask(OWN_TURN);
    s.stand(DUDE, 8);
    s.stand(foe(), 2);
    s.world.unseen.insert((me(), foe()));
    s.ask(OWN_TURN);
    assert!(s.teams().is_empty());
    assert_eq!(s.world.turned.len(), 2, "it looks there, and back");
}

#[test]
fn an_opponent_out_of_sight_gives_way_to_one_farther_off() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.struck(DUDE);
    s.ask(OWN_TURN);
    s.stand(DUDE, 3);
    s.stand(foe(), 6);
    s.world.unseen.insert((me(), DUDE));
    s.ask(OWN_TURN);
    assert_eq!(s.teams(), [0, 110]);
}

#[test]
fn nothing_runs_between_the_two_teams() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.struck(DUDE);
    s.ask(OWN_TURN);
    s.stand(DUDE, 8);
    s.stand(foe(), 2);
    s.ask(OWN_TURN);
    let words: Vec<&str> = s.world.calls.iter().map(|(w, _)| w.as_str()).collect();
    let first = words
        .iter()
        .position(|w| *w == "critter_add_trait")
        .unwrap();
    assert_eq!(words[first + 1], "critter_add_trait", "{words:?}");
}

#[test]
fn a_fight_between_others_ends_when_he_is_gone() {
    let apart = |s: &mut Scene, of: &[u32]| {
        s.world.unseen = of.iter().flat_map(|w| [(*w, DUDE), (DUDE, *w)]).collect();
    };
    let gone = |s: &mut Scene| apart(s, &[me(), foe()]);
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.tick();
    assert_eq!(s.turn(END, DUDE), None, "the round it began in");
    s.ask(OWN_TURN);
    assert_eq!(s.global(&met_global()), 1);
    assert_eq!(s.turn(END, me()), None, "only after his own turn");
    assert_eq!(s.turn(END, DUDE), None);
    // One of the two is enough, as when it began.
    for alone in [me(), foe()] {
        apart(&mut s, &[alone]);
        aim(&mut s);
        s.ask(OWN_TURN);
        assert_eq!(s.turn(END, DUDE), None);
    }
    gone(&mut s);
    aim(&mut s);
    s.ask(OWN_TURN);
    assert_eq!(s.turn(END, DUDE), Some(-1));
    s.turn(FIGHT_OVER, 0);
    assert_eq!(s.global(&others_global()), 0);
    // Shot at, he is in it wherever he stands.
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.tick();
    s.turn(END, DUDE);
    s.world.hook_args = vec![2, foe() as i32, DUDE as i32, 8, 50];
    s.hook.call(&mut s.world, ROLL);
    gone(&mut s);
    aim(&mut s);
    s.ask(OWN_TURN);
    assert_eq!(s.turn(END, DUDE), None);
}

const START: i32 = 1;

/// A round after the first, in which the merchant looks round and `does`.
fn round(s: &mut Scene, does: impl FnOnce(&mut Scene)) -> Option<i32> {
    s.turn(START, me());
    s.ask(OWN_TURN);
    does(s);
    s.turn(END, me());
    s.turn(START, DUDE);
    s.turn(END, DUDE)
}

/// A fight between others after its first round.
fn begun() -> Scene {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.tick();
    assert!(s.attacks(foe()));
    assert_eq!(s.turn(END, DUDE), None, "the round it began in");
    s.world.attacks.clear();
    s
}

fn aim(s: &mut Scene) {
    s.world.hook_args = vec![1, me() as i32, foe() as i32, 8, 50];
    s.hook.call(&mut s.world, ROLL);
}

fn walk(s: &mut Scene, who: u32) {
    s.world.objects.get_mut(&who).unwrap().hex += 1;
}

#[test]
fn a_fight_between_others_ends_when_it_stands_still() {
    let mut s = begun();
    assert_eq!(round(&mut s, aim), None, "a miss is something");
    assert_eq!(round(&mut s, |s| walk(s, me())), None, "so is a step");
    // The player's own steps are none of theirs.
    s.turn(START, me());
    s.ask(OWN_TURN);
    s.turn(END, me());
    s.turn(START, DUDE);
    walk(&mut s, DUDE);
    assert_eq!(s.turn(END, DUDE), Some(-1));
    // One of his side in it changes nothing.
    let mut s = begun();
    s.world.teams.insert(foe(), 0);
    aim(&mut s);
    assert_eq!(s.global(&others_global()), 1);
    s.turn(END, DUDE);
    assert_eq!(round(&mut s, |_| ()), Some(-1));
    // Neither does a shot at him: he only stands there.
    let at = |s: &mut Scene, from: u32, to: u32| {
        s.world.hook_args = vec![2, from as i32, to as i32, 8, 50];
        s.hook.call(&mut s.world, ROLL);
    };
    let mut s = begun();
    at(&mut s, foe(), DUDE);
    assert_eq!(round(&mut s, |_| ()), None, "the round of the shot");
    assert_eq!(round(&mut s, |s| walk(s, me())), None);
    assert_eq!(round(&mut s, |_| ()), Some(-1));
    s.turn(FIGHT_OVER, 0);
    assert_eq!(s.global(&others_global()), 0);
    // Once he shoots himself, he ends it himself, shot at again or not.
    let mut s = begun();
    at(&mut s, foe(), DUDE);
    at(&mut s, DUDE, foe());
    at(&mut s, foe(), DUDE);
    assert_eq!(round(&mut s, |_| ()), None);
    assert_eq!(round(&mut s, |_| ()), None);
}

#[test]
fn a_standstill_does_not_begin_again_where_it_stood() {
    let still = || {
        let mut s = begun();
        assert_eq!(round(&mut s, |_| ()), Some(-1));
        s.turn(FIGHT_OVER, 0);
        s
    };
    let mut s = still();
    for _ in 0..3 {
        s.tick();
        assert!(!s.attacks(foe()));
    }
    assert_eq!(s.global(&others_global()), 0);
    // Either's step is enough.
    for who in [me(), foe()] {
        let mut s = still();
        walk(&mut s, who);
        s.tick();
        assert!(s.attacks(foe()), "{who:x}");
    }
    // One that ended because he went begins again when he is back.
    let mut s = begun();
    s.world.unseen = [me(), foe()]
        .iter()
        .flat_map(|w| [(*w, DUDE), (DUDE, *w)])
        .collect();
    assert_eq!(round(&mut s, |_| ()), Some(-1));
    s.turn(FIGHT_OVER, 0);
    s.world.unseen.clear();
    s.tick();
    assert!(s.attacks(foe()));
}

#[test]
fn a_fight_between_others_goes_on_after_a_load_and_still_ends() {
    // (time gone by since its last turn, whether it is still theirs)
    for (gone, theirs) in [(0, 1), (1, 0)] {
        let mut s = begun();
        s.world.game_time = 5000;
        s.turn(1, me());
        s.world.game_time += gone;
        s.hook.call(&mut s.world, "map_enter_p_proc");
        assert_eq!(s.global(&others_global()), theirs, "{gone}");
        if theirs == 1 {
            // The round it was saved in is a full one, the next stands still.
            assert_eq!(s.turn(END, DUDE), None);
            assert_eq!(round(&mut s, |_| ()), Some(-1));
        }
    }
    // Outside a fight there is none to go on with.
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.hook.call(&mut s.world, "map_enter_p_proc");
    assert_eq!(s.global(&others_global()), 0);
}

#[test]
fn a_map_entered_has_nobody_in_its_lists() {
    let mut s = Scene::new(world_of("", 1, ENEMY, 0));
    s.sit(SECOND, SLOTS - 1);
    s.hook.call(&mut s.world, "map_enter_p_proc");
    for list in 0..s.built.module.enemies.lists.len() {
        for seat in 0..SLOTS {
            assert_eq!(s.global(&seat_global(list, seat)), 0);
        }
    }
}

#[test]
fn a_layer_without_enemies_has_nothing_of_it() {
    for (aggression, reaction) in [(1, None), (1, Some(2)), (0, ENEMY)] {
        let built = world_of("", aggression, reaction, 0);
        assert!(built.module.enemies.is_empty());
        assert!(!built.has_global(&others_global()));
    }
}
