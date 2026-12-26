//! The weapon somebody has out, `SendAssaultAlarm` and `ForceFlee`
//! (contracts 14.207).

mod rt_support;

use rt_support::{DUDE, Obj, f, key, object, pid};
use transpile::ir::{SimId, SimKind};
use transpile::source::SourceWeapon;

const ASK: &str = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult2 to player.GetWeaponAnimType * 100 + player.IsWeaponOut * 10 + IsWeaponOut\n\
endif\n\
if RtResult2 == 2\n\
set RtResult2 to 0\n\
ForceFlee\n\
endif\n\
if RtResult2 == 3\n\
set RtResult2 to 0\n\
SendAssaultAlarm player\n\
endif\n\
end\n";

#[test]
fn the_players_hand_and_another_in_a_fight() {
    let built = rt_support::build_with(ASK, |source, _| {
        source.weapons.insert(
            key(f::PISTOL),
            SourceWeapon {
                damage: 1,
                family: "1hp".into(),
                animation_type: 3,
            },
        );
    });
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    let me = object(f::R_MERCHANT);
    let (mine, his) = (0x9001, 0x9002);
    for gun in [mine, his] {
        world.objects.insert(
            gun,
            Obj {
                pid: pid(f::PISTOL) as i32,
                ..Obj::default()
            },
        );
    }
    world.objects.insert(DUDE, Obj::default());
    world.objects.insert(
        me,
        Obj {
            slots: [0, his, 0],
            ..Obj::default()
        },
    );
    // Empty hands: nothing is out. The pistol in his: 4, and out. The
    // merchant's counts in a fight alone.
    for (armed, fight, gives) in [
        (false, false, 0),
        (true, false, 410),
        (true, true, 411),
        (false, false, 0),
    ] {
        world.objects.get_mut(&DUDE).unwrap().slots[2] = if armed { mine } else { 0 };
        world.combat = fight;
        world.globals[asked] = 1;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], gives, "armed {armed}, fight {fight}");
    }
    world.globals[asked] = 2;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.fleeing, [me]);
    // The alarm over the player: who raises it attacks.
    world.combat = false;
    world.globals[asked] = 3;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.attacks, [(me, DUDE)]);
}
