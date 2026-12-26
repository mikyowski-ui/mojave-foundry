//! `SetPCEnemyOfFaction`, `GetFactionRelation` and
//! `StopCombatAlarmOnActor` (contracts 14.208).

mod rt_support;

use rt_support::{f, key};
use transpile::ir::{SimId, SimKind};

const ASK: &str = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult2 to RtGangFaction.GetFactionRelation player\n\
endif\n\
if RtResult2 == 2\n\
SetPCEnemyOfFaction RtGangFaction 1\n\
set RtResult2 to RtGangFaction.GetFactionRelation player\n\
endif\n\
if RtResult2 == 3\n\
SetPCEnemyOfFaction RtGangFaction 0\n\
set RtResult2 to 10 + RtGangFaction.GetFactionRelation player\n\
endif\n\
if RtResult2 == 4\n\
set RtResult2 to 0\n\
player.SCAOnActor\n\
endif\n\
end\n";

#[test]
fn the_players_enemy_is_said_and_asked() {
    let built = rt_support::build(ASK);
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    for (ask, gives) in [(1, 0), (2, 1), (3, 10)] {
        world.globals[asked] = ask;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], gives, "step {ask}");
    }
    world.combat = true;
    world.globals[asked] = 4;
    built.tick(&mut world, &mut merchant);
    assert!(!world.combat);
}
