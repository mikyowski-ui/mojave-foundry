//! New Vegas's companions are knocked out, not killed (contracts 14.225):
//! at every kind of hit, in and out of a fight, until it is over. Synthetic
//! data, run in the VM: the merchant travels with the player.

mod rt_support;

use rt_support::{Built, DUDE, Instance, Obj, World, build_with, f, key, object, pid};
use transpile::companions::{LIES, RISES_WITH, fallen_global};
use transpile::helpers::{HIT, HIT_HOOK, TURN, TURN_HOOK};

/// Taken along (1), sent away (2), hurt by his script (3), and killed by it
/// as the source's quests do it: sent away first (4).
const SCRIPT: &str = "if RtResult2 == 1\n\
SetPlayerTeammate 1\n\
elseif RtResult2 == 2\n\
SetPlayerTeammate 0\n\
elseif RtResult2 == 3\n\
DamageActorValue Health 5000\n\
elseif RtResult2 == 4\n\
SetPlayerTeammate 0\n\
Kill\n\
endif\n\
set RtResult2 to 0";

const START: i32 = 1;
const END: i32 = 0;
const OVER: i32 = -2;
const ABRUPT: i32 = -1;

const DEAD: i32 = 0x80;
const HIT_FLAG: i32 = 0x100;
const CRITICAL: i32 = 0x200;
/// Knocked out and down, a leg crippled.
const HARD: i32 = 0x07;

fn me() -> u32 {
    object(f::R_MERCHANT)
}

fn guard() -> u32 {
    object(f::R_GUARD)
}

struct Fight {
    built: Built,
    world: World,
    hook: Instance,
    merchant: Instance,
}

impl Fight {
    /// The merchant travels with the player and has 40 hit points; a fight
    /// is on.
    fn new() -> Self {
        let built = build_with(SCRIPT, |_, _| {});
        let (mut world, merchant) = built.run_merchant();
        let plan = built.out.plan.programs.iter();
        let plan = plan.clone().find(|p| p.kind == "helpers").expect("a hook");
        let hook = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        let mut fight = Self {
            built,
            world,
            hook,
            merchant,
        };
        fight.says(1);
        assert!(fight.world.party.contains(&me()));
        for (who, hp) in [(me(), 40), (guard(), 40), (DUDE, 40)] {
            fight.world.hp_now.insert(who, hp);
            fight.world.hp_max.insert(who, 40);
        }
        fight.world.listed = [me(), guard(), DUDE].into();
        fight.world.combat = true;
        fight
    }

    /// His script does `order` at his next tick.
    fn says(&mut self, order: i32) {
        let g = self.built.result(2);
        self.world.globals[g] = order;
        self.tick();
    }

    fn tick(&mut self) {
        self.built.tick(&mut self.world, &mut self.merchant);
    }

    /// The hook's word on a hit: damage, effects and push of the victim,
    /// damage and effects of who strikes.
    fn hook(&mut self, from: u32, to: u32, hit: [i32; 4]) -> [Option<i32>; 5] {
        let [much, does, own, own_does] = hit;
        self.world.hook_args = vec![
            to as i32,
            from as i32,
            much,
            own,
            does,
            own_does,
            0,
            8,
            2,
            1,
            3,
            0,
        ];
        self.world.hook_returns.clear();
        self.hook.call(&mut self.world, HIT);
        let back = &self.world.hook_returns;
        [0, 2, 4, 1, 3].map(|index| back.get(&index).copied())
    }

    /// A hit of so much on the merchant, dealt as the engine deals it.
    fn struck(&mut self, much: i32) {
        let back = self.hook(guard(), me(), [much, HIT_FLAG, 0, 0]);
        *self.world.hp_now.get_mut(&me()).unwrap() -= back[0].unwrap_or(much);
        assert!(self.hp() > 0, "he lives");
    }

    /// An event of the turns; whether the turn is taken away.
    fn turn(&mut self, event: i32, who: u32) -> bool {
        if event < 0 {
            self.world.combat = false;
        }
        self.world.hook_args = vec![event, who as i32, 0];
        self.world.hook_returns.clear();
        self.hook.call(&mut self.world, TURN);
        self.world.hook_returns.get(&0) == Some(&1)
    }

    fn hp(&self) -> i32 {
        self.world.hp_now[&me()]
    }

    fn lies(&self) -> bool {
        self.world.sleepers.contains(&me())
    }

    fn noted(&self) -> bool {
        self.world.globals[self.built.global(&fallen_global(&key(f::MERCHANT)))] != 0
    }

    /// The merchant lies, out of the fight.
    fn down() -> Self {
        let mut fight = Self::new();
        fight.struck(100);
        fight.turn(START, DUDE);
        assert!(fight.lies());
        fight
    }
}

#[test]
fn no_hit_kills_a_companion() {
    let mut fight = Fight::new();
    let (deadly, keeps) = (HIT_FLAG | DEAD, HIT_FLAG);
    // (hit points, damage and effects of the hit, the word on it)
    for (hp, much, does, word) in [
        (40, 39, HIT_FLAG, None),
        (40, 40, deadly, Some((39, keeps))),
        (40, 400, deadly, Some((39, keeps))),
        // A burst's last shots, or a blast, at one who lies already.
        (1, 30, deadly, Some((0, keeps))),
        // A critical that kills whatever the damage.
        (40, 3, deadly | CRITICAL, Some((39, HIT_FLAG | CRITICAL))),
        // One that knocks out or down is the engine's, unless he falls.
        (40, 10, HIT_FLAG | HARD, None),
        (40, 50, HIT_FLAG | HARD, Some((39, HIT_FLAG | 0x04))),
    ] {
        fight.world.hp_now.insert(me(), hp);
        let back = fight.hook(guard(), me(), [much, does, 0, 0]);
        let want = [
            word.map(|w| w.0),
            word.map(|w| w.1),
            word.map(|_| 0),
            None,
            None,
        ];
        assert_eq!(back, want, "{hp} hit points, {much} damage, {does:#x}");
    }
}

#[test]
fn he_does_not_kill_himself_either() {
    let mut fight = Fight::new();
    let back = fight.hook(me(), guard(), [90, HIT_FLAG, 60, HARD | DEAD]);
    assert_eq!(back, [None, None, None, Some(39), Some(0x04)]);
}

#[test]
fn everybody_else_dies_as_before() {
    let mut fight = Fight::new();
    let deadly = [400, HIT_FLAG | DEAD, 400, DEAD];
    assert_eq!(fight.hook(DUDE, guard(), deadly), [None; 5]);
    assert_eq!(fight.hook(guard(), DUDE, deadly), [None; 5]);
    // The player is of the engine's party as well.
    fight.world.party.insert(DUDE);
    assert_eq!(fight.hook(guard(), DUDE, deadly), [None; 5]);
    // Another of the same looks, who travels with nobody.
    let double = Obj {
        pid: pid(f::MERCHANT) as i32,
        ..Obj::default()
    };
    fight.world.objects.insert(300, double);
    fight.world.hp_now.insert(300, 40);
    assert_eq!(fight.hook(guard(), 300, deadly), [None; 5]);
    // Sent away, or turned on the player, he is nobody's companion.
    fight.world.combat = false;
    fight.says(2);
    assert_eq!(fight.hook(guard(), me(), deadly), [None; 5]);
}

#[test]
fn he_lies_out_of_the_fight_until_it_is_over() {
    let mut fight = Fight::new();
    fight.struck(100);
    assert!(!fight.turn(END, guard()));
    assert!(!fight.lies(), "what struck him still plays");
    assert!(!fight.turn(START, DUDE), "the player has his turn");
    assert!(fight.lies());
    assert!(!fight.world.listed.contains(&me()), "nobody's enemy");
    let there = &fight.world.objects[&me()];
    assert_eq!((there.hex, there.elevation), (20_104 - 4, 0));
    // Struck again where he lies: awake for the engine, he lies again.
    fight.struck(20);
    fight.world.sleepers.clear();
    fight.turn(START, guard());
    assert!(fight.lies());
    assert_eq!(fight.hp(), 1);
    assert!(fight.turn(START, me()), "he has no turn");
    for over in [OVER, ABRUPT] {
        let mut fight = Fight::down();
        assert!(!fight.turn(over, guard()));
        assert!(!fight.lies() && !fight.noted());
        assert_eq!(fight.hp(), 1 + 40 * RISES_WITH / 100);
        fight.world.calls.clear();
        fight.tick();
        assert!(!fight.lies());
    }
}

#[test]
fn a_fight_that_ends_with_the_blow_leaves_him_standing() {
    let mut fight = Fight::new();
    fight.struck(100);
    fight.turn(OVER, guard());
    assert!(!fight.lies());
    assert_eq!(fight.hp(), 1 + 40 * RISES_WITH / 100);
}

#[test]
fn whoever_heals_him_gets_him_up() {
    let mut fight = Fight::down();
    fight.world.hp_now.insert(me(), 15);
    fight.turn(START, DUDE);
    assert!(!fight.lies() && !fight.noted());
    assert_eq!(fight.hp(), 15, "no more than he was given");
}

#[test]
fn outside_a_fight_he_lies_for_a_while() {
    let mut fight = Fight::new();
    fight.world.combat = false;
    fight.says(3);
    assert_eq!(fight.hp(), 1, "his script's loss of Health kills him not");
    let there = fight.world.party.contains(&me());
    assert!(there && fight.world.calls_of("kill_critter").is_empty());
    let begins = fight.world.game_time;
    let mut lay = 0;
    while fight.hp() == 1 {
        fight.world.game_time += 9;
        fight.world.self_obj = me();
        fight.merchant.call(&mut fight.world, "critter_p_proc");
        lay += i32::from(fight.lies());
        assert!(fight.world.game_time < begins + 10 * LIES, "he gets up");
    }
    assert!(lay > 5, "{lay}");
    assert!(!fight.lies() && !fight.noted());
    assert_eq!(fight.hp(), 1 + 40 * RISES_WITH / 100);
}

/// The engine enters the map of a saved game before it has the party and the
/// fight again; who sleeps is saved with it.
#[test]
fn saved_in_the_fight_he_still_lies_when_it_is_loaded() {
    let mut fight = Fight::down();
    let party = std::mem::take(&mut fight.world.party);
    fight.world.combat = false;
    fight.hook.call(&mut fight.world, "map_enter_p_proc");
    fight.world.self_obj = me();
    fight.merchant.call(&mut fight.world, "map_enter_p_proc");
    fight.world.party = party;
    fight.world.combat = true;
    fight.turn(START, DUDE);
    assert!(fight.lies() && fight.noted());
    assert_eq!(fight.hp(), 1);
    fight.turn(OVER, DUDE);
    assert!(!fight.lies() && fight.hp() > 1);
}

/// A quest that wants him dead takes him out of the party and kills him.
#[test]
fn a_quest_can_still_kill_him() {
    let mut fight = Fight::new();
    fight.world.combat = false;
    fight.says(4);
    assert!(!fight.world.party.contains(&me()));
    // His own death waits for the end of what runs.
    fight.tick();
    fight.tick();
    let killed = fight.world.calls_of("kill_critter");
    assert!(
        fight.hp() <= 0 || killed.iter().any(|c| c[0] == me() as i32),
        "{:?}",
        fight.world.calls
    );
}

/// The player leaves the map: the engine wakes who goes with him.
#[test]
fn he_goes_with_the_player_and_gets_up() {
    let mut fight = Fight::down();
    fight.world.combat = false;
    fight.world.sleepers.clear();
    fight.hook.call(&mut fight.world, "map_enter_p_proc");
    fight.world.game_time += LIES;
    fight.tick();
    assert!(!fight.lies() && !fight.noted());
    assert!(fight.hp() > 1);
}

#[test]
fn sent_away_where_he_lies_he_gets_up_too() {
    let mut fight = Fight::down();
    fight.world.party.remove(&me());
    fight.turn(OVER, guard());
    assert!(fight.lies(), "no longer the fight's to wake");
    fight.world.game_time += LIES;
    fight.tick();
    assert!(!fight.lies() && !fight.noted());
}

/// One who has copies elsewhere: his copy on the map does nothing for him.
#[test]
fn a_copy_of_him_does_not_wake_him() {
    let mut fight = Fight::down();
    let copy = Obj {
        pid: pid(f::MERCHANT) as i32,
        ..Obj::default()
    };
    fight.world.objects.insert(300, copy);
    fight.world.combat = false;
    fight.world.game_time += LIES;
    fight.world.self_obj = 300;
    fight.merchant.call(&mut fight.world, "critter_p_proc");
    assert!(fight.lies() && fight.noted());
    assert_eq!(fight.hp(), 1);
}

/// Fallout 3's companions die, and its programs hold nothing of this; nor do
/// New Vegas's when nobody is taken along.
#[test]
fn elsewhere_nothing_changes() {
    let fo3 = build_with(SCRIPT, |s, _| "fallout3".clone_into(&mut s.game));
    let alone = build_with("SetPlayerTeammate 0", |_, _| {});
    for built in [fo3, alone] {
        assert!(!built.has_global(&fallen_global(&key(f::MERCHANT))));
        let plan = &built.out.plan;
        assert!(plan.programs.iter().all(|p| p.kind != "helpers"));
        assert!(
            plan.sources
                .values()
                .all(|s| !s.contains("mod_set_sleeping"))
        );
    }
    let fight = Fight::new();
    for point in [HIT_HOOK, TURN_HOOK] {
        let hooks = &fight.built.out.plan.hooks;
        assert!(hooks.iter().any(|h| h.point == point), "{point}");
    }
}
