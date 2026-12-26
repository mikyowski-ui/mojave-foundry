//! `GetPlayerTeammate` and `MoveToFade` (contracts 14.206).

mod rt_support;

use rt_support::{DUDE, Obj, f, key, object};
use transpile::ir::{FuncId, SimId, SimKind};

const ASK: &str = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult2 to 10\n\
if GetPlayerTeammate == 1\n\
set RtResult2 to 11\n\
endif\n\
endif\n\
end\n";

#[test]
fn whoever_the_party_holds_is_a_teammate() {
    let built = rt_support::build(ASK);
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    let me = object(f::R_MERCHANT);
    world.objects.insert(
        me,
        Obj {
            pid: 0x0100_0005,
            ..Obj::default()
        },
    );
    world.objects.insert(DUDE, Obj::default());
    for (member, gives) in [(false, 0), (true, 1), (false, 0)] {
        if member {
            world.party.insert(me);
        } else {
            world.party.remove(&me);
        }
        world.globals[asked] = 1;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], 10 + gives);
    }
}

/// The short form is the long one.
#[test]
fn move_to_fade_is_move_to_marker_with_fade() {
    assert_eq!(
        FuncId::named("MoveToFade"),
        FuncId::named("MoveToMarkerWithFade")
    );
    assert!(FuncId::named("MoveToFade").is_some());
}
