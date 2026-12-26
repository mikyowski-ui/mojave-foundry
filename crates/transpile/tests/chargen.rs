//! Character creation's menus (`transpile::chargen`, contracts 11.20): each
//! opens the engine's character editor (`mod_character_editor`) until the
//! player has left it once with Done, and the race and sex menu's
//! `MenuMode 1036` block runs with the `GameMode` blocks, after the editor
//! closes. Run in the engine's VM with the runtime test host, whose editor
//! always returns Done. Everything is invented.

mod rt_support;

use rt_support::{DUDE, Instance, World, f, key};
use transpile::ir::{SimId, SimKind};

const SCRIPT: &str = "scn RtMerchantScript\n\
begin MenuMode 1036\n\
if RtResult == 36\n\
set RtResult to 40\n\
endif\n\
end\n\
begin GameMode\n\
if RtResult2 == 7\n\
set RtResult to 36\n\
ShowRaceMenu\n\
GetPlayerName\n\
set RtResult2 to 0\n\
endif\n\
end\n";

#[test]
fn a_character_creation_menu_opens_the_engine_editor_until_done() {
    let built = rt_support::build(SCRIPT);
    let done = built.global(&transpile::chargen::done_global());
    let result = built.global(&SimId::of(SimKind::Global, &key(f::RESULT)));
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_character_editor"),
        vec![vec![0]],
        "one editor, on the player's sheet: the second menu finds it done"
    );
    assert_eq!(world.globals[done], 1);
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.globals[result], 40,
        "the race menu's MenuMode block ran on the next tick"
    );
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_character_editor").len(),
        1,
        "no editor once character creation is done"
    );
}

/// Fallout 3's S.P.E.C.I.A.L. book (`ShowSPECIALBookMenu`, short form
/// `ssbmp`, with the number the source passes) is a character creation
/// menu too: the editor, until it is done.
#[test]
fn the_special_book_menu_opens_the_engine_editor() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 7\n\
ssbmp 40\n\
set RtResult2 to 0\n\
endif\n\
end\n";
    let built = rt_support::build(script);
    let done = built.global(&transpile::chargen::done_global());
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.calls_of("mod_character_editor"), vec![vec![0]]);
    assert_eq!(world.globals[done], 1);
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_character_editor").len(),
        1,
        "no editor once character creation is done"
    );
}

/// `IsCurrentFurnitureRef` (contracts 11.21): an actor is in the furniture
/// while it stands within one hex of it on its elevation, as the sitting
/// model reads `GetSitting`; walking away is standing up. The guard
/// stands in for the seat here.
#[test]
fn an_actor_is_in_the_furniture_it_stands_beside() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtMerchantRef.IsCurrentFurnitureRef RtGuardRef\n\
set RtResult to 1\n\
else\n\
set RtResult to 2\n\
endif\n\
end\n";
    let built = rt_support::build(script);
    let result = built.global(&SimId::of(SimKind::Global, &key(f::RESULT)));
    let (mut world, mut merchant) = built.run_merchant();
    let merchant_obj = rt_support::object(f::R_MERCHANT);
    let guard_obj = rt_support::object(f::R_GUARD);
    // The named objects' exports (`r1`, `r2`), as the engine sets them.
    world.exports.insert(b"r1".to_vec(), merchant_obj as i32);
    world.exports.insert(b"r2".to_vec(), guard_obj as i32);
    let guard_hex = world.objects[&guard_obj].hex;
    for (hex, elevation, expected, what) in [
        (guard_hex + 1, 0, 1, "beside the seat"),
        (guard_hex + 600, 0, 2, "walked away"),
        (guard_hex + 1, 1, 2, "on another elevation"),
    ] {
        let m = world.objects.get_mut(&merchant_obj).unwrap();
        m.hex = hex;
        m.elevation = elevation;
        world.objects.get_mut(&guard_obj).unwrap().elevation = 0;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[result], expected, "{what}");
    }
}

/// `SexChange` (contracts 14.150): the player's sex on the character sheet
/// becomes the one named, twice the same changes nothing, and without a
/// name it is the other one. A change renews the figure: what the player
/// carries goes away and back in one run of the dispatcher, the armor on
/// again, not in a fight and not with something in a hand.
#[test]
fn sex_change_sets_the_players_sex_and_renews_the_figure() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
player.sexChange male 1\n\
elseif RtResult2 == 2\n\
player.sexChange female 1\n\
elseif RtResult2 == 3\n\
player.SexChange\n\
endif\n\
if RtResult2 > 0\n\
set RtResult to player.GetIsSex female\n\
endif\n\
set RtResult2 to 0\n\
end\n";
    let built = rt_support::build(script);
    let result = built.global(&SimId::of(SimKind::Global, &key(f::RESULT)));
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.stats.insert(34, 0);
    let figure = built.global(&transpile::chargen::figure_global());
    for (asked, sex, renew) in [
        // The mark is the map's number (1 here) and 2.
        (2, 1, 3),
        (2, 1, 0),
        (1, 0, 3),
        (1, 0, 0),
        (3, 1, 3),
        (3, 0, 3),
    ] {
        world.globals[result2] = asked;
        world.globals[figure] = 0;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.stats[&34], sex, "asked {asked}");
        assert_eq!(world.globals[result], sex, "what a line reads");
        assert_eq!(world.globals[figure], renew, "only when it changed");
    }

    // The dispatcher renews the figure, once.
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "dispatcher")
        .expect("a dispatcher");
    let armor = world.give(DUDE, f::ARMOR);
    let rifle = world.give(DUDE, f::RIFLE);
    world.give(DUDE, f::MISC);
    let slots = |world: &mut World, slots: [u32; 3]| {
        world.objects.get_mut(&DUDE).unwrap().slots[..3].copy_from_slice(&slots);
    };
    let before = world.objects[&DUDE].inventory.clone();
    // Loading the program runs its `start`. A hand holds something, then
    // the other one, then a fight is on: it waits.
    slots(&mut world, [armor, rifle, 0]);
    let mut dispatcher = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    slots(&mut world, [armor, 0, rifle]);
    dispatcher.call(&mut world, "start");
    slots(&mut world, [armor, 0, 0]);
    world.combat = true;
    dispatcher.call(&mut world, "start");
    assert!(world.calls_of("move_obj_inven_to_obj").is_empty());
    assert_eq!(world.globals[figure], 3, "it still waits");
    world.combat = false;
    // The player is still animated (the door's `use`): it waits (14.150).
    world.set_off.insert(DUDE, world.game_time);
    dispatcher.call(&mut world, "start");
    assert!(world.calls_of("move_obj_inven_to_obj").is_empty());
    assert_eq!(world.globals[figure], 3, "not while animated");
    world.set_off.clear();
    dispatcher.call(&mut world, "start");
    dispatcher.call(&mut world, "start");
    let moved = world.calls_of("move_obj_inven_to_obj");
    assert_eq!(moved.len(), 2, "away and back, once");
    assert_eq!(moved[0][0], DUDE as i32);
    assert_eq!((moved[1][0], moved[1][1]), (moved[0][1], DUDE as i32));
    assert_eq!(world.globals[figure], 0);
    assert_eq!(
        world.objects[&DUDE].inventory, before,
        "the same things in the same order"
    );
    assert_eq!(world.objects[&DUDE].slots[..3], [armor, 0, 0]);
    assert!(!world.objects.contains_key(&(moved[0][1] as u32)));
}

/// Nobody but the player changes sex: counted, not silent.
#[test]
fn sex_change_of_somebody_else_is_a_fallback() {
    let script = "scn RtMerchantScript\nbegin GameMode\nSexChange female\nend\n";
    let built = rt_support::build(script);
    let said = built.fallbacks();
    assert!(said.iter().any(|r| r.contains("SexChange")), "{said:?}");
}

/// Every command and condition no table knows is told with its calls and
/// the quests with objectives it belongs to, however rare it is.
#[test]
fn an_unknown_command_is_told_with_its_quest() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
frobnicate 1\n\
player.Frobnicate 2\n\
twiddle 3\n\
SetStage RtQuest 10\n\
end\n";
    let built = rt_support::build_with(script, |source, _| {
        let quest = source.quests.get_mut(&key(f::QUEST)).unwrap();
        quest.stages[0].entries[0].script = Some(transpile::source::SourceBody {
            source: "Frobnicate 3\nStopQuest RtQuest".to_owned(),
            ..Default::default()
        });
    });
    let told: Vec<(String, u64, Vec<String>)> = transpile::diag::unknown_calls(&built.module)
        .into_iter()
        .map(|u| {
            (
                u.name.to_lowercase(),
                u.calls,
                u.quests.into_iter().collect(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("frobnicate".to_owned(), 3, vec!["RtQuest".to_owned()]),
            ("twiddle".to_owned(), 1, vec![]),
        ]
    );
    let sections = transpile::diag::summarize(&built.module);
    let all: usize = sections.iter().map(|s| s.reasons.len()).sum();
    let left: usize = sections.iter().map(|s| s.left_out(1).0).sum();
    let shown: usize = sections.iter().map(|s| s.top_reasons(1).len()).sum();
    assert_eq!(left + shown, all);
}

/// A script that offers its menus again behind buttons (contracts 14.156):
/// what the player picks opens the editor although creation is done, what
/// follows by itself does not, and nothing is taken from the player.
#[test]
fn a_door_that_offers_the_menus_again_opens_the_editor_and_takes_nothing() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 7\n\
set RtResult2 to 0\n\
set RtResult to GetButtonPressed\n\
if RtResult == -1\n\
player.SetAV Strength 5\n\
RewardXP RtResult2\n\
ShowRaceMenu\n\
SetSPECIALPoints 40\n\
endif\n\
SetTagSkills 3\n\
endif\n\
end\n";
    let built = rt_support::build(script);
    let done = built.global(&transpile::chargen::done_global());
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.globals[done] = 1;
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_character_editor"),
        vec![vec![0], vec![0]],
        "the two picked menus, not the one that follows"
    );
    assert_eq!(world.globals[done], 1);
    assert!(
        world.calls_of("set_critter_stat").is_empty(),
        "SPECIAL kept"
    );
    assert!(world.calls_of("give_exp_points").is_empty(), "no XP twice");
}

/// The wait for the animation has an end: on another map none of the one the
/// sex changed on is left, so the figure is renewed there (14.150).
#[test]
fn the_figure_is_renewed_on_the_next_map_whatever_the_engine_says() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
player.SexChange\n\
endif\n\
set RtResult2 to 0\n\
end\n";
    let built = rt_support::build(script);
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.stats.insert(34, 0);
    let figure = built.global(&transpile::chargen::figure_global());
    world.globals[result2] = 1;
    built.tick(&mut world, &mut merchant);
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "dispatcher")
        .expect("a dispatcher");
    world.set_off.insert(DUDE, world.game_time);
    let mut dispatcher = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    dispatcher.call(&mut world, "start");
    assert!(world.calls_of("move_obj_inven_to_obj").is_empty());
    world.map_index = 2;
    dispatcher.call(&mut world, "start");
    assert_eq!(world.calls_of("move_obj_inven_to_obj").len(), 2);
    assert_eq!(world.globals[figure], 0);
}

/// `SetTagSkills` (contracts 14.186) has an editor of its own after creation
/// is done, once; what `SetPlayerTagSkill` proposed is named first, and a
/// door back opens it again.
#[test]
fn the_choice_of_tag_skills_opens_the_editor_once_more() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 7\n\
GetPlayerName\n\
elseif RtResult2 == 8\n\
SetPlayerTagSkill Science 0\n\
SetPlayerTagSkill Medicine 2\n\
SetTagSkills 3\n\
SetTagSkills 3\n\
endif\n\
set RtResult2 to 0\n\
end\n";
    let built = rt_support::build(script);
    let done = built.global(&transpile::chargen::done_global());
    let tags = built.global(&transpile::chargen::tags_global());
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.globals[result2] = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.calls_of("mod_character_editor").len(), 1);
    assert_eq!((world.globals[done], world.globals[tags]), (1, 0));
    world.globals[result2] = 8;
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_character_editor").len(),
        2,
        "once more, and only once"
    );
    assert_eq!(world.globals[tags], 1);
    // One line for each proposed skill (the host keeps no texts).
    let lines = world.calls_of("message_str");
    assert_eq!(world.displayed.len(), 2);
    assert_ne!(lines[0][1], lines[1][1]);
    world.globals[result2] = 8;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.calls_of("mod_character_editor").len(), 2);

    // Refused (a talk is open): asked for still, and the dispatcher opens
    // it afterwards, once.
    world.globals[tags] = 0;
    world.editor_results = [-1].into();
    world.globals[result2] = 8;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[tags], 2);
    let before = world.calls_of("mod_character_editor").len();
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "dispatcher")
        .expect("a dispatcher");
    let mut dispatcher = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    dispatcher.call(&mut world, "start");
    dispatcher.call(&mut world, "start");
    assert_eq!(world.calls_of("mod_character_editor").len(), before + 1);
    assert_eq!(world.globals[tags], 1);
}
