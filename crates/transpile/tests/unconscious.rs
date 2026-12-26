//! `SetUnconscious` (contracts 14.176): another's word reaches the actor's
//! own program, an inactive actor's turn in a fight ends his part in it,
//! and a script that switches its actor off has had its first pass before
//! he attacks. Run in the engine's VM with the runtime test host.
//! Everything is invented.

mod rt_support;

use rt_support::{Instance, World, f, key, object};
use transpile::actor_state::{IS_OFF, SLEEP, UNCONSCIOUS_AV, WAKE, av_global};
use transpile::ir::{AiData, BaseFiles, PlacedKind, PlacedObject, SimConfig, SimId, SimKind};
use transpile::source::{
    SourceBase, SourceBody, SourceMenuItem, SourceRef, SourceRelation, SourceTerminal,
};
use transpile::{build_module, lower_layer};

const L_FLAGS: usize = 7;
const INACTIVE: i32 = 8;

const SWITCHER: &str = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
RtGuardRef.SetUnconscious 1\n\
elseif RtResult2 == 2\n\
RtGuardRef.SetUnconscious 0\n\
elseif RtResult2 == 3\n\
set RtResult2 to RtGuardRef.GetUnconscious + 10\n\
endif\n\
if RtResult2 < 10\n\
set RtResult2 to 0\n\
endif\n\
end\n";

#[test]
fn another_switches_an_actor_off_and_on_and_his_own_program_takes_it_up() {
    let built = rt_support::build(SWITCHER);
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let word = built.global(&av_global(&key(f::R_GUARD), UNCONSCIOUS_AV));
    let (mut world, mut merchant) = built.run_merchant();
    let plan = built.program("critter", f::GUARD);
    let mut guards = World::new(&built.module, plan.local_vars as usize);
    guards.self_obj = object(f::R_GUARD);
    let mut guard = Instance::load(&plan.stem, built.bytes(plan), &mut guards);
    for (order, told, inactive) in [(1, SLEEP, true), (2, WAKE, false), (1, SLEEP, true)] {
        world.globals[asked] = order;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[word], told);
        // Asked before he has taken it up: already what was asked.
        world.globals[asked] = 3;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], 10 + i32::from(inactive));
        guards.globals[word] = world.globals[word];
        guards.game_time += 100;
        guard.call(&mut guards, "critter_p_proc");
        assert_eq!(guards.locals[L_FLAGS] & INACTIVE != 0, inactive);
        let now = if inactive { IS_OFF } else { 0 };
        assert_eq!(guards.globals[word], now, "taken up: what he is");
        world.globals[word] = now;
        world.globals[asked] = 3;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[asked], 10 + i32::from(inactive));
    }

    // Asleep, his turn in a fight comes: not taken, and a change of floor
    // and back ends his part in the fight. A turn awake is his.
    guards.fixed_param = 4;
    guard.call(&mut guards, "combat_p_proc");
    assert_eq!(guards.calls_of("script_overrides").len(), 1);
    let moves = guards.calls_of("move_to");
    assert_eq!(moves.len(), 2);
    assert_ne!(moves[0][2], moves[1][2], "another floor, then his own");
    guards.globals[word] = WAKE;
    guard.call(&mut guards, "combat_p_proc");
    assert_eq!(guards.calls_of("script_overrides").len(), 1);
    assert_eq!(guards.calls_of("move_to").len(), 2);
}

#[test]
fn whom_his_script_switches_off_attacks_nobody_before_its_first_pass() {
    let script = "scn RtMerchantScript\n\
short once\n\
begin GameMode\n\
if once == 0\n\
SetUnconscious 1\n\
set once to 1\n\
elseif RtResult2 == 2\n\
SetUnconscious 0\n\
endif\n\
end\n";
    let built = rt_support::build_with(script, |source, _| {
        let merchant = source.actors.get_mut(&key(f::MERCHANT)).unwrap();
        merchant.ai = Some(AiData {
            aggression: 2,
            ..AiData::default()
        });
        let town = source.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
        town.relations.push(SourceRelation {
            other: key(f::PLAYER_FACTION),
            modifier: 0,
            reaction: Some(1),
        });
    });
    let asked = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    // As on a map: the entry comes first, and sets the `GameMode` timer.
    world.game_time += 100;
    merchant.call(&mut world, "map_enter_p_proc");
    merchant.call(&mut world, "critter_p_proc");
    for _ in 0..3 {
        built.tick(&mut world, &mut merchant);
    }
    assert!(world.attacks.is_empty(), "{:?}", world.attacks);
    world.globals[asked] = 2;
    built.tick(&mut world, &mut merchant);
    built.tick(&mut world, &mut merchant);
    assert!(!world.attacks.is_empty(), "woken, he begins");
}

/// A terminal's items name their turret by `GetLinkedRef` through a `ref`
/// variable: he is one of the switched, with a global and a program.
#[test]
fn a_terminals_linked_reference_is_switched_too() {
    const TERM: u32 = 0xD00;
    const R_TERM: u32 = 0xD01;
    let (mut source, mut slice) = rt_support::source("scn RtMerchantScript\n");
    source.bases.insert(
        key(TERM),
        SourceBase {
            sig: "TERM".to_owned(),
            editor_id: Some("RtTerm".to_owned()),
            script: None,
        },
    );
    source.refs.insert(
        key(R_TERM),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: None,
            base: Some(key(TERM)),
            linked_ref: Some(key(f::R_GUARD)),
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(key(R_TERM), key(TERM));
    source.terminals.insert(
        key(TERM),
        SourceTerminal {
            editor_id: Some("RtTerm".to_owned()),
            header: Some("TURRETS".to_owned()),
            difficulty: 0,
            flags: 2,
            server: 0,
            password_note: None,
            items: vec![SourceMenuItem {
                text: Some("Off".to_owned()),
                result: None,
                flags: 0,
                display_note: None,
                sub_terminal: None,
                script: Some(SourceBody {
                    source: "ref myLink\nset myLink to getLinkedRef\nmyLink.SetUnconscious 1\n"
                        .to_owned(),
                    ..SourceBody::default()
                }),
                conditions: Vec::new(),
            }],
        },
    );
    slice.placement.objects.push(PlacedObject {
        kind: PlacedKind::Terminal,
        hex: 20_108,
        object_id: Some(rt_support::object(R_TERM) - 100),
        reference: Some(key(R_TERM)),
        base: Some(key(TERM)),
        ..slice.placement.objects[0].clone()
    });
    let facts = rt_support::facts(&slice);
    let module = build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    let id = av_global(&key(f::R_GUARD), UNCONSCIOUS_AV);
    let _ = out;
    assert!(
        module
            .globals_in_allocation_order()
            .iter()
            .any(|g| g.id == id)
    );
}
