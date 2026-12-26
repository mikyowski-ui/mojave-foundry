//! `GetLOS` (contracts 14.194).

mod rt_support;

use rt_support::{DUDE, Obj, f, key, object};
use transpile::ir::{SimId, SimKind};

const LOOK: &str = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult2 to 10\n\
if GetLOS Player == 1\n\
set RtResult2 to 11\n\
endif\n\
endif\n\
end\n";

/// What the asker sees of the player, after `set` shaped the two.
#[test]
fn the_living_see_by_the_engines_word_and_a_body_within_reach() {
    let built = rt_support::build(LOOK);
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    let guard = object(f::R_MERCHANT);
    let at = |hex, elevation, damage| Obj {
        hex,
        elevation,
        damage,
        ..Obj::default()
    };
    // (asker, player, the engine's word says no, what `GetLOS` gives)
    let cases = [
        (at(20100, 0, 0), at(20102, 0, 0), false, 1),
        (at(20100, 0, 0), at(20102, 0, 0), true, 0),
        (at(20100, 0, 0), at(20102, 1, 0), false, 0),
        (at(20100, 0, 1), at(20102, 0, 0), false, 0),
        // A body: by the distance alone.
        (at(20100, 0, 0), at(20105, 0, 1), true, 1),
        (at(20100, 0, 0), at(20130, 0, 1), true, 0),
    ];
    for (i, (who, what, unseen, gives)) in cases.into_iter().enumerate() {
        world.objects.insert(guard, who);
        world.objects.insert(DUDE, what);
        world.unseen.clear();
        if unseen {
            world.unseen.insert((guard, DUDE));
        }
        world.globals[asked] = 1;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], 10 + gives, "case {i}");
    }
    // Hidden: not seen.
    world.objects.insert(guard, at(20100, 0, 0));
    world.objects.insert(DUDE, at(20102, 0, 0));
    world.unseen.clear();
    world.hidden.insert(DUDE);
    world.globals[asked] = 1;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[asked], 10);
}
