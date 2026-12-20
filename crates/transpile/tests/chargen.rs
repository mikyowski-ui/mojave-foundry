//! Character creation's menus (`transpile::chargen`, contracts 11.20): each
//! opens the engine's character editor (`mod_character_editor`) until the
//! player has left it once with Done, and the race and sex menu's
//! `MenuMode 1036` block runs with the `GameMode` blocks, after the editor
//! closes. Run in the engine's VM with the runtime test host, whose editor
//! always returns Done. Everything is invented.

mod rt_support;

use rt_support::{f, key};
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
