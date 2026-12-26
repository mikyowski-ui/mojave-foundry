//! Items the player uses (contracts 11.12): a weapon's `OnFire` blocks run
//! when the player uses the item the converter made of it, from the item
//! watcher's `HOOK_USEOBJ` procedure, which ends the engine's own use with
//! the item kept. A layer without such an item registers no hook and gets
//! no procedure. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, f, key, object, pid};
use transpile::ir::{SimId, SimKind};
use transpile::item_events::{
    AIDED_HIT, HIT_HOOK, ITEM_USED, LIMB_USED, REST_HOOK, RESTED, TREAT_HOOK, USE_HOOK, var_global,
};
use transpile::lowered::ProgramPlan;
use transpile::obscript::DeclaredVar;
use transpile::source::{LimbAid, SimSource, SourceBody, SourceName, SourceScript};
use vault_vm::WordSet;
use vault_vm::extensions::{self, PushKind};

const PISTOL_SCRIPT: u32 = 0x860;
const RIFLE_SCRIPT: u32 = 0x861;

/// The merchant's code names the pistol, the rifle and the misc item (so
/// the layer carries them); the pistol's script is `pistol`, with a
/// variable `shots`, and the rifle's is `rifle`.
fn world(pistol: &str, rifle: &str) -> Built {
    build_with(
        "set RtResult to player.GetItemCount RtPistol\n\
         set RtResult to player.GetItemCount RtRifle\n\
         set RtResult to player.GetItemCount RtMisc\n",
        |s, _| {
            for (form, base, name, body) in [
                (PISTOL_SCRIPT, f::PISTOL, "RtPistolScript", pistol),
                (RIFLE_SCRIPT, f::RIFLE, "RtRifleScript", rifle),
            ] {
                s.names.push(SourceName {
                    form: key(form),
                    sig: "SCPT".to_owned(),
                    editor_id: name.to_owned(),
                });
                s.base_scripts.insert(key(base), key(form));
                s.scripts.insert(
                    key(form),
                    SourceScript {
                        editor_id: Some(name.to_owned()),
                        script_type: 0,
                        body: SourceBody {
                            source: format!("scn {name}\nshort shots\n{body}"),
                            vars: vec![DeclaredVar {
                                index: 1,
                                name: "shots".to_owned(),
                                flags: 1,
                            }],
                            references: Vec::new(),
                        },
                    },
                );
            }
            s.names.sort();
        },
    )
}

fn watcher_plan(built: &Built) -> Option<&ProgramPlan> {
    built.out.plan.programs.iter().find(|p| p.kind == "items")
}

fn watcher(built: &Built) -> (World, Instance) {
    let plan = watcher_plan(built).expect("the item watcher");
    let mut world = World::new(&built.module, 0);
    let instance = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    (world, instance)
}

/// The engine's `HOOK_USEOBJ` chain for `user` using `item`: what the
/// procedure returned, `None` when it left the return unset.
fn use_item(world: &mut World, watcher: &mut Instance, user: u32, item: u32) -> Option<i32> {
    world.hook_args = vec![user as i32, item as i32];
    world.hook_returns.clear();
    watcher.call(world, ITEM_USED);
    world.hook_returns.get(&0).copied()
}

const FIRE: &str = "BEGIN onfire\n  set shots to shots + 1\n  \
                    set RtResult to RtResult + 1\nend\n";

#[test]
fn using_the_item_runs_its_on_fire_block_once_and_keeps_the_item() {
    let built = world(
        FIRE,
        "begin OnFire\n  set RtResult2 to RtResult2 + 1\n  return\nend\n",
    );
    let shots = built.global(&var_global(
        &SimId::of(SimKind::Script, &key(PISTOL_SCRIPT)),
        1,
    ));
    let (mut world, mut watcher) = watcher(&built);
    let (one, two) = (built.result(1), built.result(2));
    let pistol = world.give(DUDE, f::PISTOL);
    let rifle = world.give(DUDE, f::RIFLE);
    // Carrying it, and the watcher's polls, run nothing.
    watcher.call(&mut world, "start");
    assert_eq!((world.globals[one], world.globals[two]), (0, 0));
    // One use, one run; 0 ends the engine's action and keeps the item.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!((world.globals[one], world.globals[two]), (1, 0));
    watcher.call(&mut world, "start");
    assert_eq!(world.globals[one], 1);
    assert_eq!(world.carried(DUDE).len(), 2);
    // Each item runs its own; a block that returns early still ends it.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, rifle), Some(0));
    assert_eq!((world.globals[one], world.globals[two]), (1, 1));
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[one], 2);
    assert_eq!(world.globals[shots], 2, "the script's variable is a global");
}

/// A gadget's script that activates somebody or something placed reaches
/// their own program, through the activation mailbox.
#[test]
fn the_block_may_activate_a_placed_reference() {
    let built = world(
        "begin OnFire\n  RtGuardRef.Activate player 1\nend\n",
        "begin GameMode\nend\n",
    );
    let mailbox = built.global(&transpile::actor_state::av_global(
        &key(f::R_GUARD),
        transpile::actor_state::ACTIVATION_AV,
    ));
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[mailbox], 1, "activated by the player");
}

#[test]
fn another_item_or_another_user_is_left_to_the_engine() {
    let built = world(FIRE, "begin GameMode\nend\n");
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    for (user, item) in [
        (DUDE, world.give(DUDE, f::MISC)),
        (DUDE, world.give(DUDE, f::RIFLE)),
        (object(f::R_GUARD), pistol),
    ] {
        assert_eq!(use_item(&mut world, &mut watcher, user, item), None);
    }
    assert_eq!(world.globals[built.result(1)], 0);
}

#[test]
fn only_a_layer_with_an_on_fire_item_has_the_procedure_and_the_hook() {
    let use_rows = |built: &Built| -> Vec<(String, String)> {
        built
            .out
            .plan
            .hooks
            .iter()
            .filter(|h| h.point == USE_HOOK)
            .map(|h| (h.file.clone(), h.procedure.clone()))
            .collect()
    };
    // With one: the row names the watcher's procedure; the equip half of
    // the same script is polled as before.
    let equip = "begin OnEquip player\n  set RtResult2 to 1\nend\n";
    let with = world(&format!("{FIRE}{equip}"), "begin GameMode\nend\n");
    assert_eq!(
        use_rows(&with),
        [("mxitems.int".to_owned(), ITEM_USED.to_owned())]
    );
    assert_eq!(
        watcher_plan(&with).unwrap().procedures,
        ["root", "start", "it_1", "fi_1", ITEM_USED]
    );
    // A watched item without the block: the watcher as before.
    let without = world(equip, "begin GameMode\nend\n");
    assert!(use_rows(&without).is_empty());
    let plan = watcher_plan(&without).unwrap();
    assert_eq!(plan.procedures, ["root", "start", "it_1"]);
    assert!(!without.asm(plan).contains("hook"));
    // No watched item: no watcher.
    let none = world("begin GameMode\nend\n", "begin GameMode\nend\n");
    assert!(use_rows(&none).is_empty());
    assert!(watcher_plan(&none).is_none());
}

#[test]
fn an_unknown_call_in_the_block_is_reported_and_the_rest_runs() {
    let built = world(
        "begin OnFire\n  RtNoSuchCall\n  set RtResult to 5\nend\n",
        "begin GameMode\nend\n",
    );
    let about: Vec<String> = built.module.scripts[&SimId::of(SimKind::Script, &key(PISTOL_SCRIPT))]
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert!(
        about.iter().any(|m| m.contains("RtNoSuchCall")),
        "{about:?}"
    );
    assert!(
        about.iter().all(|m| !m.contains("is not run in Pass 2")),
        "{about:?}"
    );
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[built.result(1)], 5);
}

#[test]
fn the_hook_words_are_the_engines() {
    let words = WordSet::FALLOUT2.with_mods(true);
    for (word, number) in transpile::codegen::words::HOOK
        .iter()
        .zip([0x8306, 0x8307, 0x8308])
    {
        assert_eq!(
            transpile::codegen::WORDS.word_named(word.name),
            Some(number)
        );
        let spec = extensions::opcode_in(&words, number).expect("a manifest word");
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args));
        assert_eq!(spec.push != PushKind::None, word.push);
    }
    // The engine's point: (user, object used), one return.
    let point = vault_vm::sfall::hook_row(18).expect("the hook");
    assert_eq!(point.name, USE_HOOK);
}

/// A layer whose misc item has the stimpak's effect.
fn aid_world() -> Built {
    build_with(
        "set RtResult to player.GetItemCount RtMisc\n\
         set RtResult to player.GetItemCount RtPistol\n",
        |s, _| {
            let aid = LimbAid {
                one: true,
                ..LimbAid::default()
            };
            s.limb_aids.insert(key(f::MISC), aid);
        },
    )
}

const BAG_SCRIPT: u32 = 0x862;

/// The misc item gets `aid`'s effects and one, of 60 seconds, with the
/// script `body` (none for an empty one).
fn bag(s: &mut SimSource, mut aid: LimbAid, body: &str) {
    if !body.is_empty() {
        let script = SourceScript {
            script_type: 0x100,
            editor_id: Some("RtBagScript".to_owned()),
            body: SourceBody {
                source: format!("scn RtBagScript\n{body}"),
                ..SourceBody::default()
            },
        };
        s.scripts.insert(key(BAG_SCRIPT), script);
        aid.scripts.insert(key(BAG_SCRIPT), 60);
    }
    s.limb_aids.insert(key(f::MISC), aid);
}

/// A layer whose misc item has `aid`'s effects and one with the script
/// `body` (none for an empty one).
fn bag_world(aid: LimbAid, body: &str) -> Built {
    build_with(
        "set RtResult to player.GetItemCount RtMisc\n\
         set RtResult to player.GetItemCount RtPistol\n",
        |s, _| bag(s, aid, body),
    )
}

/// The user's injuries, and what the hook answers, after one use of the misc
/// item by the player with `damage`.
fn use_bag(built: &Built, damage: i32) -> (i32, Option<i32>) {
    let (mut world, mut watcher) = watcher(built);
    let bag = world.give(DUDE, f::MISC);
    world.objects.get_mut(&DUDE).unwrap().damage = damage;
    world.hook_args = vec![DUDE as i32, DUDE as i32, bag as i32];
    world.hook_returns.clear();
    watcher.call(&mut world, LIMB_USED);
    let answer = world.hook_returns.get(&0).copied();
    (world.objects[&DUDE].damage, answer)
}

/// The block of the source's doctor's bag: every body part.
const ALL_PARTS: &str = "begin ScriptEffectStart\n\
    RestoreActorValue PerceptionCondition 100\n\
    RestoreActorValue EnduranceCondition 100\n\
    RestoreActorValue LeftAttackCondition 100\n\
    RestoreActorValue RightAttackCondition 100\n\
    RestoreActorValue LeftMobilityCondition 100\n\
    RestoreActorValue RightMobilityCondition 100\n\
    end\n";

#[test]
fn a_bag_mends_what_its_script_restores_and_is_kept_when_all_is_whole() {
    let bag = bag_world(LimbAid::default(), ALL_PARTS);
    assert_eq!(use_bag(&bag, 0x7C), (0, None));
    assert_eq!(use_bag(&bag, 0x42), (0x02, None), "prone is no limb");
    assert_eq!(use_bag(&bag, 0x02), (0x02, Some(0)), "kept");
    // One that does more is used as ever.
    let other = LimbAid {
        other: true,
        ..LimbAid::default()
    };
    let more = bag_world(other, ALL_PARTS);
    assert_eq!(use_bag(&more, 0x14), (0, None));
    assert_eq!(use_bag(&more, 0), (0, None));
    // Only the parts it names, in full, when it begins, for certain.
    let some = bag_world(
        LimbAid::default(),
        "begin ScriptEffectStart\n\
         RestoreActorValue LeftMobilityCondition 100\n\
         RestoreActorValue RightMobilityCondition 50\n\
         if player.GetLevel > 5\n\
         RestoreActorValue LeftAttackCondition 100\n\
         endif\n\
         end\n\
         begin ScriptEffectFinish\n\
         RestoreActorValue RightAttackCondition 100\n\
         end\n",
    );
    assert_eq!(use_bag(&some, 0x7C), (0x78, None));
    assert_eq!(use_bag(&some, 0x78), (0x78, Some(0)));
}

/// One use of the misc item, whose effect has the script `body`, by `user`
/// on `target`: what the player carries more, the result global, the answer.
fn gift(built: &Built, target: u32, user: u32) -> (Vec<i32>, i32, Option<i32>) {
    let (mut world, mut watcher) = watcher(built);
    let item = world.give(DUDE, f::MISC);
    let had = world.carried(DUDE).len();
    world.hook_args = vec![target as i32, user as i32, item as i32];
    world.hook_returns.clear();
    watcher.call(&mut world, LIMB_USED);
    let has = world.carried(DUDE);
    (
        has[had..].to_vec(),
        world.globals[built.result(1)],
        world.hook_returns.get(&0).copied(),
    )
}

#[test]
fn a_use_gives_what_its_effects_script_gives_to_the_player_alone() {
    let pistol = pid(f::PISTOL) as i32;
    let cap = bag_world(
        LimbAid {
            other: true,
            ..LimbAid::default()
        },
        "begin ScriptEffectStart\nadditem RtPistol 1\nend\n",
    );
    assert_eq!(gift(&cap, DUDE, DUDE), (vec![pistol], 0, None), "used up");
    let guard = object(f::R_GUARD);
    assert_eq!(gift(&cap, guard, DUDE), (vec![], 0, None));
    assert_eq!(gift(&cap, guard, guard), (vec![], 0, None));
    // It runs now, so no report says that it does not.
    let about = cap.fallbacks();
    assert!(
        about.iter().all(|m| !m.contains("ScriptEffectStart")),
        "{about:?}"
    );
    // One arm or the other.
    let draw = |rest: &str| {
        bag_world(
            LimbAid::default(),
            &format!(
                "begin ScriptEffectStart\nif {rest}\nadditem RtPistol 1\nelse\n\
                 player.additem RtRifle 1\nendif\nend\n"
            ),
        )
    };
    let rifle = pid(f::RIFLE) as i32;
    assert_eq!(gift(&draw("1 == 1"), DUDE, DUDE).0, [pistol]);
    assert_eq!(gift(&draw("1 == 2"), DUDE, DUDE).0, [rifle]);
}

#[test]
fn an_item_that_gives_itself_back_is_kept_and_the_rest_runs() {
    let body = "begin ScriptEffectStart\n\
        set RtResult to 7\n\
        player.AddItem RtMisc 1 1\n\
        end\n\
        begin ScriptEffectUpdate\nend\n";
    let radio = bag_world(LimbAid::default(), body);
    assert_eq!(gift(&radio, DUDE, DUDE), (vec![], 7, Some(0)));
    // One that does more is used up and given anew.
    let other = LimbAid {
        other: true,
        ..LimbAid::default()
    };
    let more = bag_world(other, body);
    let misc = pid(f::MISC) as i32;
    assert_eq!(gift(&more, DUDE, DUDE), (vec![misc], 7, None));
}

#[test]
fn an_effect_that_restores_limbs_mends_all_and_another_script_none() {
    let all = LimbAid {
        all: true,
        ..LimbAid::default()
    };
    let hydra = bag_world(all, "");
    assert_eq!(use_bag(&hydra, 0x7C), (0, None));
    assert_eq!(use_bag(&hydra, 0), (0, Some(0)));
    let psycho = bag_world(
        LimbAid::default(),
        "begin ScriptEffectStart\nplayer.ModActorValue Strength 1\nend\n",
    );
    assert!(psycho.module.limb_aids.is_empty());
    assert!((psycho.out.plan.hooks.iter()).all(|h| h.point != TREAT_HOOK));
}

/// A layer whose misc item has an effect of 60 seconds with a script that
/// lends a perk: a quarter more damage.
fn power_world(body: &str) -> Built {
    let perk = key(POWER);
    build_with("set RtResult to player.GetItemCount RtMisc\n", |s, _| {
        s.names.push(SourceName {
            form: perk.clone(),
            sig: "PERK".to_owned(),
            editor_id: "RtPower".to_owned(),
        });
        s.names.sort();
        s.damage_perks.insert(perk, 125);
        bag(s, LimbAid::default(), body);
    })
}

const POWER: u32 = 0x8F1;

/// The damage after the engine's `HOOK_COMBATDAMAGE` for a hit of `damage`:
/// the return, and what a later member reads.
fn hit(world: &mut World, watcher: &mut Instance, by: u32, damage: i32) -> (Option<i32>, i32) {
    let target = object(f::R_GUARD) as i32;
    world.hook_args = vec![target, by as i32, damage, 0, 0, 0, 0, 0, 2, 1, 0, 0];
    world.hook_returns.clear();
    watcher.call(world, AIDED_HIT);
    assert!(world.hook_returns.keys().all(|&index| index == 0));
    (world.hook_returns.get(&0).copied(), world.hook_args[2])
}

#[test]
fn a_drug_that_lends_a_damage_perk_makes_the_players_hits_harder_for_its_time() {
    let lends = "begin ScriptEffectStart\nAddPerk RtPower\nend\n\
        begin ScriptEffectFinish\nRemovePerk RtPower\nend\n";
    let built = power_world(lends);
    let row =
        (built.out.plan.hooks.iter()).find(|h| h.point == HIT_HOOK && h.procedure == AIDED_HIT);
    assert!(row.is_some());
    let (mut world, mut watcher) = watcher(&built);
    let guard = object(f::R_GUARD);
    let drug = world.give(DUDE, f::MISC);
    world.game_time = 1000;
    assert_eq!(
        hit(&mut world, &mut watcher, DUDE, 10),
        (None, 10),
        "before"
    );
    // Used by another, or on another: the player gets nothing.
    treat(&mut world, &mut watcher, guard, DUDE, drug);
    treat(&mut world, &mut watcher, DUDE, guard, drug);
    assert_eq!(hit(&mut world, &mut watcher, DUDE, 10), (None, 10));
    treat(&mut world, &mut watcher, DUDE, DUDE, drug);
    // 12.5 is 13; nothing stays nothing.
    for (does, more) in [(10, 13), (100, 125), (1, 1), (0, 0)] {
        let got = hit(&mut world, &mut watcher, DUDE, does);
        assert_eq!(got, (Some(more), more), "{does}");
    }
    assert_eq!(
        hit(&mut world, &mut watcher, guard, 10),
        (None, 10),
        "a foe"
    );
    // Sixty seconds are thirty minutes of the game here.
    world.game_time = 1000 + 30 * 600 - 1;
    assert_eq!(hit(&mut world, &mut watcher, DUDE, 100).0, Some(125));
    world.game_time += 1;
    assert_eq!(
        hit(&mut world, &mut watcher, DUDE, 100),
        (None, 100),
        "over"
    );
    // A second dose does not add up, it lasts longer.
    treat(&mut world, &mut watcher, DUDE, DUDE, drug);
    world.game_time += 10 * 600;
    treat(&mut world, &mut watcher, DUDE, DUDE, drug);
    world.game_time += 25 * 600;
    assert_eq!(hit(&mut world, &mut watcher, DUDE, 100).0, Some(125));
}

#[test]
fn a_perk_that_is_not_taken_away_again_is_no_drugs_work() {
    let keeps = power_world("begin ScriptEffectStart\nAddPerk RtPower\nend\n");
    assert!(keeps.module.damage_aids.is_empty());
    assert!((keeps.out.plan.hooks.iter()).all(|h| h.procedure != AIDED_HIT));
}

/// The engine's `HOOK_USEOBJON` for `user` treating `target` with `item`:
/// the target's injuries after it. The return must stay unset, so that the
/// engine uses the item itself.
fn treat(world: &mut World, watcher: &mut Instance, target: u32, user: u32, item: u32) -> i32 {
    world.hook_args = vec![target as i32, user as i32, item as i32];
    world.hook_returns.clear();
    watcher.call(world, LIMB_USED);
    assert!(world.hook_returns.is_empty());
    world.objects[&target].damage
}

#[test]
fn a_stimpak_mends_one_limb_a_use_legs_first() {
    let built = aid_world();
    let (mut world, mut watcher) = watcher(&built);
    let aid = world.give(DUDE, f::MISC);
    // Prone (2) is no limb and stays.
    world.objects.get_mut(&DUDE).unwrap().damage = 0x7E;
    for left in [0x7A, 0x72, 0x62, 0x42, 0x02, 0x02] {
        assert_eq!(treat(&mut world, &mut watcher, DUDE, DUDE, aid), left);
    }
}

#[test]
fn a_stimpak_mends_whom_it_is_used_on_and_other_items_nobody() {
    let built = aid_world();
    let (mut world, mut watcher) = watcher(&built);
    let guard = object(f::R_GUARD);
    let aid = world.give(DUDE, f::MISC);
    let pistol = world.give(DUDE, f::PISTOL);
    for who in [DUDE, guard] {
        world.objects.get_mut(&who).unwrap().damage = 0x14;
    }
    assert_eq!(treat(&mut world, &mut watcher, guard, DUDE, pistol), 0x14);
    assert_eq!(treat(&mut world, &mut watcher, guard, DUDE, aid), 0x10);
    assert_eq!(world.objects[&DUDE].damage, 0x14, "the user is not treated");
    // A dead one stays as he fell.
    world.objects.get_mut(&guard).unwrap().damage = 0x81;
    world.objects.get_mut(&guard).unwrap().damage |= 0x10;
    assert_eq!(treat(&mut world, &mut watcher, guard, DUDE, aid), 0x91);
}

#[test]
fn a_rest_of_an_hour_that_ends_by_itself_mends_every_limb() {
    let built = aid_world();
    let (mut world, mut watcher) = watcher(&built);
    for (state, hours, minutes, left) in [
        // Still going, broken off, too short.
        (0, 6, 0, 0x54),
        (-1, 6, 0, 0x54),
        (1, 0, 30, 0x54),
        (1, 1, 0, 0),
        (1, 6, 0, 0),
    ] {
        world.objects.get_mut(&DUDE).unwrap().damage = 0x54;
        world.hook_args = vec![1000, state, hours, minutes];
        world.hook_returns.clear();
        watcher.call(&mut world, RESTED);
        assert!(world.hook_returns.is_empty(), "the rest goes as it would");
        assert_eq!(
            world.objects[&DUDE].damage, left,
            "{state} {hours} {minutes}"
        );
    }
}

#[test]
fn only_a_source_with_the_effect_has_the_hooks_that_mend() {
    let rows = |built: &Built| -> Vec<(String, String)> {
        (built.out.plan.hooks.iter())
            .filter(|h| h.point == TREAT_HOOK || h.point == REST_HOOK)
            .map(|h| (h.point.clone(), h.procedure.clone()))
            .collect()
    };
    let own = |point: &str, procedure: &str| (point.to_owned(), procedure.to_owned());
    assert_eq!(
        rows(&aid_world()),
        [own(TREAT_HOOK, LIMB_USED), own(REST_HOOK, RESTED)]
    );
    assert!(rows(&book_world()).is_empty());
    for (number, name) in [(8, TREAT_HOOK), (30, REST_HOOK)] {
        assert_eq!(
            vault_vm::sfall::hook_row(number).expect("the hook").name,
            name
        );
    }
}

/// A layer whose misc item is a book of Medicine (actor value 37), which is
/// First Aid (6) and Doctor (7) here, at three points a book.
fn book_world() -> Built {
    build_with(
        "set RtResult to player.GetItemCount RtMisc\n",
        |s, facts| {
            s.skill_books.insert(key(f::MISC), 37);
            facts.book_skills.insert(37, vec![6, 7]);
            facts.book_points = 3;
        },
    )
}

#[test]
fn a_skill_book_raises_the_skills_by_points_and_is_spent() {
    let built = book_world();
    let (mut world, mut watcher) = watcher(&built);
    world.skills.insert(6, 20);
    world.skills.insert(7, 30);
    world.tagged.insert(7);
    let book = world.give(DUDE, f::MISC);
    // 1: the engine destroys the book.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, book), Some(1));
    // The tagged skill gains two a point: three points are four here.
    assert_eq!((world.skills[&6], world.skills[&7]), (23, 34));
    // The next book gives it two, so both books are six.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, book), Some(1));
    assert_eq!((world.skills[&6], world.skills[&7]), (26, 36));
    let said = &world.displayed;
    assert_eq!(
        said.last().map(String::as_str),
        Some("You read the book: First Aid and Doctor +3."),
        "{said:?}"
    );
}

#[test]
fn a_skill_book_raises_no_skill_above_the_sources_limit() {
    let built = book_world();
    let (mut world, mut watcher) = watcher(&built);
    world.skills.insert(6, 99);
    world.skills.insert(7, 120);
    let book = world.give(DUDE, f::MISC);
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, book), Some(1));
    assert_eq!((world.skills[&6], world.skills[&7]), (100, 120));
}

/// A bobblehead's ten points of a tagged skill are ten, not ten invested
/// (which would be twenty).
#[test]
fn a_skill_given_by_a_script_is_given_in_points_of_skill() {
    let built = build_with("player.ModActorValue Guns 10\n", |_, _| {});
    let (mut world, mut merchant) = built.run_merchant();
    world.skills.insert(0, 40);
    world.tagged.insert(0);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.skills[&0], 50);
}

#[test]
fn a_perk_that_adds_book_points_adds_them_for_who_has_it() {
    let perk = transpile::runtime_state::perk_global(&key(0x8F0));
    let built = build_with(
        "set RtResult to player.GetItemCount RtMisc\n",
        |s, facts| {
            s.skill_books.insert(key(f::MISC), 37);
            s.book_perks.insert(key(0x8F0), 1);
            facts.book_skills.insert(37, vec![6]);
            facts.book_points = 3;
        },
    );
    let has = built.global(&perk);
    let (mut world, mut watcher) = watcher(&built);
    let book = world.give(DUDE, f::MISC);
    world.skills.insert(6, 20);
    use_item(&mut world, &mut watcher, DUDE, book);
    assert_eq!(world.skills[&6], 23);
    world.globals[has] = 1;
    use_item(&mut world, &mut watcher, DUDE, book);
    assert_eq!(world.skills[&6], 27);
    assert_eq!(
        world.displayed.last().map(String::as_str),
        Some("You read the book: First Aid +4.")
    );
}

#[test]
fn survival_is_read_as_outdoorsman() {
    let built = build_with("set RtResult to player.GetActorValue Survival\n", |_, _| {});
    let (mut world, mut merchant) = built.run_merchant();
    world.skills.insert(17, 42);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 42);
}

/// What a script is told of the player, a talk condition must ask too:
/// radiation and Survival were answered to scripts and folded to 0 there.
#[test]
fn every_value_a_script_is_told_stays_a_read_in_conditions() {
    use transpile::ir::ActorValue;
    for av in (0..=76).map(ActorValue) {
        let Some(name) = av.name() else { continue };
        let built = build_with(
            &format!("set RtResult to player.GetActorValue {name}\n"),
            |_, _| {},
        );
        let unread = format!("actor value {} has no engine read", av.0);
        let told = !built.fallbacks().iter().any(|f| f.contains(&unread));
        // The AI's values and a record's speed are a person's only.
        if told && av.0 != 26 {
            assert!(av.is_read(), "{} {name}: a condition folds it", av.0);
        }
    }
}
