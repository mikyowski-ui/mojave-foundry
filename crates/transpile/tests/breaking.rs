//! Things that break and scripted shots (contracts 14.62), on the small
//! invented world of the runtime tests: two buses of one base, one of them
//! named by other code, and a guard whose package shoots at that one.
//!
//! A bus has 750 health and four stages: at 80, 65, 50 and 0 percent left.
//! The third caps a blow, counts as destroyed and burns on (100 a second).

mod rt_support;

use rt_support::{Built, Instance, World, f, key, object};
use transpile::actor_state::{DAMAGE_AV, SHOT_AV, SHOT_UNIT, av_global};
use transpile::destruction::{Blast, Destruction, Stage};
use transpile::ir::{
    BaseFiles, PackageEvent, PlacedKind, PlacedObject, Runner, SimConfig, SimId, SimKind, SimSlice,
};
use transpile::source::{
    SimSource, SourceBase, SourceBody, SourceCondition, SourceLocation, SourceName, SourcePackage,
    SourceRef, SourceScript, SourceShooting, SourceTarget, SourceWeapon,
};
use vault_formats::geometry::HexGrid;

const BUS: u32 = 0x900;
const BUS_SCRIPT: u32 = 0x901;
/// Named by code.
const R_BUS: u32 = 0xC10;
/// The other one, which nobody names.
const R_BUS2: u32 = 0xC11;
/// A marker three hexes from the second bus.
const R_MARK: u32 = 0xC12;
const SHOOT: u32 = 0x910;
const BUS_HEX: i32 = 20_120;
const BUS2_HEX: i32 = 22_120;
/// The world objects of the two buses.
const O_BUS: u32 = 60;
const O_BUS2: u32 = 61;

/// The attack animations and the turn (`anim`'s second operand).
const SINGLE: i32 = 45;
const BURST: i32 = 46;
const TURN: i32 = 1000;

/// How the guard shoots.
struct Shooting {
    at: u32,
    family: &'static str,
    flags: u32,
    bursts: Option<u16>,
    shots: (u16, u16),
    /// The package's conditions.
    conditions: Vec<SourceCondition>,
    /// The result script of the package's end.
    ended: &'static str,
}

const PLAIN: Shooting = Shooting {
    at: R_BUS,
    family: "2hr",
    flags: 0,
    bursts: Some(2),
    shots: (2, 2),
    conditions: Vec::new(),
    ended: "",
};

fn world(merchant: &str, shooting: Option<Shooting>) -> Built {
    world_with(merchant, shooting, |_, _| ())
}

/// [`world`], changed before it is built.
fn world_with(
    merchant: &str,
    shooting: Option<Shooting>,
    change: impl FnOnce(&mut SimSource, &mut SimSlice),
) -> Built {
    let (mut source, mut slice) = rt_support::source(merchant);
    for (form, sig, name) in [
        (BUS, "MSTT", "RtBus"),
        (BUS_SCRIPT, "SCPT", "RtBusScript"),
        (R_BUS, "REFR", "RtBusRef"),
        (SHOOT, "PACK", "RtShoot"),
    ] {
        source.names.push(SourceName {
            form: key(form),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    source.names.sort();
    source.scripts.insert(
        key(BUS_SCRIPT),
        SourceScript {
            editor_id: Some("RtBusScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn RtBusScript\n\
                         begin OnDestructionStageChange 3\n\
                         set RtResult to RtResult + 1\n\
                         end\n\
                         begin OnDestructionStageChange\n\
                         set RtResult2 to RtResult2 * 10 + GetDestructionStage\n\
                         end\n\
                         begin OnActivate\n\
                         DamageObject 200\n\
                         end\n"
                    .to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    source.bases.insert(
        key(BUS),
        SourceBase {
            sig: "MSTT".to_owned(),
            editor_id: Some("RtBus".to_owned()),
            script: Some(key(BUS_SCRIPT)),
        },
    );
    source.base_scripts.insert(key(BUS), key(BUS_SCRIPT));
    let stage = |percent, number, flags, self_damage| Stage {
        percent,
        number,
        flags,
        self_damage,
        explosion: None,
    };
    source.destruction.insert(
        key(BUS),
        Destruction {
            health: 750,
            stages: vec![
                stage(80, 1, 0, 0),
                stage(65, 2, 0, 0),
                stage(50, 3, 5, 100),
                stage(0, 4, 0, 0),
            ],
        },
    );
    for (form, name, id, hex) in [
        (R_BUS, Some("RtBusRef"), O_BUS, BUS_HEX),
        (R_BUS2, None, O_BUS2, BUS2_HEX),
    ] {
        source.refs.insert(
            key(form),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: name.map(str::to_owned),
                base: Some(key(BUS)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: false,
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        source.ref_bases.insert(key(form), key(BUS));
        slice.placement.objects.push(PlacedObject {
            map: rt_support::MAP.to_owned(),
            map_number: 1,
            hex: hex as u32,
            kind: PlacedKind::Scenery,
            object_id: Some(id),
            pid: Some(0x0200_0060),
            reference: Some(key(form)),
            base: Some(key(BUS)),
            ..PlacedObject::default()
        });
    }
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        hex: BUS2_HEX as u32 + 3,
        kind: PlacedKind::Scenery,
        reference: Some(key(R_MARK)),
        base: Some(key(0x902)),
        marker: true,
        ..PlacedObject::default()
    });
    source.weapons.insert(
        key(f::RIFLE),
        SourceWeapon {
            damage: 50,
            family: shooting.as_ref().map_or("2hr", |s| s.family).to_owned(),
            animation_type: 5,
        },
    );
    if let Some(s) = shooting {
        source.packages.insert(
            key(SHOOT),
            SourcePackage {
                editor_id: Some("RtShoot".to_owned()),
                package_type: 16,
                flags: 0,
                behaviour_flags: 0,
                type_flags: 0,
                schedule: None,
                location: Some(SourceLocation {
                    location_type: 3,
                    form: None,
                    value: 0,
                    radius: 0,
                }),
                target: Some(SourceTarget {
                    target_type: 1,
                    form: Some(key(f::RIFLE)),
                    value: 0,
                    count: 0,
                }),
                conditions: s.conditions,
                events: (!s.ended.is_empty())
                    .then(|| {
                        let body = SourceBody {
                            source: s.ended.to_owned(),
                            vars: Vec::new(),
                            references: Vec::new(),
                        };
                        (PackageEvent::End, Some(body))
                    })
                    .into_iter()
                    .collect(),
                topic: None,
                patrol_repeats: None,
            },
        );
        source.shooting.insert(
            key(SHOOT),
            SourceShooting {
                target: Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(s.at)),
                    value: 0,
                    count: 0,
                }),
                flags: s.flags,
                bursts: s.bursts,
                shots: s.shots,
                pause: (3.0, 3.0),
            },
        );
        source.actors.get_mut(&key(f::GUARD)).unwrap().packages = vec![key(SHOOT)];
    }
    change(&mut source, &mut slice);
    let mut facts = rt_support::facts(&slice);
    facts
        .base_scripts
        .insert(key(BUS), SimId::of(SimKind::Script, &key(BUS_SCRIPT)));
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            rt_support::assert_program_ok(path, bytes);
        }
    }
    Built { module, out }
}

/// A running object with its own locals.
struct Running {
    me: u32,
    locals: Vec<i32>,
    program: Instance,
}

impl Running {
    fn new(built: &Built, world: &mut World, kind: &str, base: u32, me: u32) -> Self {
        let plan = built.program(kind, base);
        world.self_obj = me;
        world.locals = vec![0; plan.local_vars as usize];
        let program = Instance::load(&plan.stem, built.bytes(plan), world);
        let mut out = Self {
            me,
            locals: world.locals.clone(),
            program,
        };
        out.call(world, "map_enter_p_proc");
        out
    }

    fn call(&mut self, world: &mut World, procedure: &str) {
        self.call_with(world, procedure, 1);
    }

    fn call_with(&mut self, world: &mut World, procedure: &str, param: i32) {
        world.self_obj = self.me;
        world.fixed_param = param;
        std::mem::swap(&mut world.locals, &mut self.locals);
        self.program.call(world, procedure);
        std::mem::swap(&mut world.locals, &mut self.locals);
    }
}

fn empty(built: &Built) -> World {
    let mut world = World::new(&built.module, 0);
    for (id, hex) in [(O_BUS, BUS_HEX), (O_BUS2, BUS2_HEX)] {
        world.objects.insert(
            id,
            rt_support::Obj {
                pid: 0x0200_0060,
                hex,
                ..rt_support::Obj::default()
            },
        );
    }
    world
}

fn damage(built: &Built) -> usize {
    built.global(&av_global(&key(R_BUS), DAMAGE_AV))
}

/// The attack animations the world has seen, without the turns.
fn attacks(world: &World) -> Vec<(i32, i32)> {
    world
        .calls_of("anim")
        .into_iter()
        .filter(|a| a[1] != TURN)
        .map(|a| (a[0], a[1]))
        .collect()
}

#[test]
fn a_blow_stops_at_the_capped_stage_and_its_block_runs_once() {
    let built = world(
        "if s == 0\nset s to 1\nRtBusRef.DamageObject 1000\nendif\n\
         set RtResult2 to RtBusRef.GetDestructionStage * 10 + RtBusRef.GetDestroyed\n",
        None,
    );
    let (mut w, mut merchant) = built.run_merchant();
    built.tick(&mut w, &mut merchant);
    assert_eq!(w.globals[damage(&built)], 375, "not past half its health");
    assert_eq!(w.globals[built.result(2)], 31, "stage 3, destroyed");

    let mut w2 = empty(&built);
    w2.globals = w.globals.clone();
    w2.globals[built.result(2)] = 0;
    let mut bus = Running::new(&built, &mut w2, "object", BUS, O_BUS);
    bus.call(&mut w2, "timed_event_p_proc");
    assert_eq!(w2.globals[built.result(1)], 1, "the block of stage 3");
    assert_eq!(w2.globals[built.result(2)], 3, "the block of any stage");
    // It burns: 100 a second, up to its last stage.
    for _ in 0..2 {
        bus.call(&mut w2, "timed_event_p_proc");
    }
    assert_eq!(w2.globals[damage(&built)], 675);
    assert_eq!(w2.globals[built.result(2)], 3, "still the same stage");
    for _ in 0..4 {
        bus.call(&mut w2, "timed_event_p_proc");
    }
    assert_eq!(w2.globals[damage(&built)], 750, "no more than its health");
    assert_eq!(w2.globals[built.result(1)], 1, "stage 3 once");
    assert_eq!(w2.globals[built.result(2)], 34, "stage 4 once");
}

/// The locals are what a save keeps of an instance: a program loaded anew
/// on them does not run the stage's block again.
#[test]
fn a_stage_is_not_repeated_after_a_load() {
    let built = world("RtBusRef.DamageObject 1000\n", None);
    let mut w = empty(&built);
    w.globals[damage(&built)] = 750;
    let mut bus = Running::new(&built, &mut w, "object", BUS, O_BUS);
    bus.call(&mut w, "timed_event_p_proc");
    assert_eq!(
        (w.globals[built.result(1)], w.globals[built.result(2)]),
        (1, 44),
        "two blows in a second: the capped stage and the last, the others not"
    );
    let kept = bus.locals.clone();
    let mut again = Running::new(&built, &mut w, "object", BUS, O_BUS);
    again.locals = kept;
    again.call(&mut w, "map_enter_p_proc");
    again.call(&mut w, "timed_event_p_proc");
    assert_eq!(w.globals[built.result(2)], 44, "once");
}

#[test]
fn a_thing_nobody_names_keeps_its_damage_itself() {
    let built = world("RtBusRef.DamageObject 1\n", None);
    assert!(!built.has_global(&av_global(&key(R_BUS2), DAMAGE_AV)));
    let mut w = empty(&built);
    let mut named = Running::new(&built, &mut w, "object", BUS, O_BUS);
    let mut other = Running::new(&built, &mut w, "object", BUS, O_BUS2);
    w.source_obj = rt_support::DUDE;
    other.call(&mut w, "use_p_proc");
    assert_eq!(w.globals[damage(&built)], 0, "the named one is whole");
    named.call(&mut w, "timed_event_p_proc");
    assert_eq!(w.globals[built.result(2)], 0);
    other.call(&mut w, "timed_event_p_proc");
    assert_eq!(w.globals[built.result(2)], 1, "200 of 750: stage 1");
    // The one of the two that is named answers to its global.
    named.call(&mut w, "use_p_proc");
    assert_eq!(w.globals[damage(&built)], 200);
}

#[test]
fn a_package_shoots_its_bursts_at_a_thing_and_ends() {
    let built = world("", Some(PLAIN));
    let slot = &built.module.runs[&key(f::GUARD)].slots[0];
    assert_eq!((slot.runner, slot.fallback.as_ref()), (Runner::Shoot, None));
    let mut w = empty(&built);
    let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
    let me = object(f::R_GUARD) as i32;
    let mut at = Vec::new();
    for tick in 1..=30 {
        w.game_time += 5;
        let before = attacks(&w).len();
        guard.call(&mut w, "critter_p_proc");
        let now = attacks(&w).len();
        assert!(now <= before + 1, "one animation a tick");
        if now > before {
            at.push(tick * 5);
        }
    }
    assert_eq!(attacks(&w), vec![(me, SINGLE); 4], "two bursts of two");
    assert!(at[1] - at[0] < 30 && at[2] - at[1] >= 30, "{at:?}");
    assert_eq!(w.globals[damage(&built)], 200, "50 a shot");
    let turns = w.calls_of("rotation_to_tile");
    assert_eq!(turns.len(), 4);
    assert!(turns.iter().all(|t| t[1] == BUS_HEX), "{turns:?}");
}

#[test]
fn nobody_shoots_in_a_fight() {
    let built = world("", Some(PLAIN));
    let mut w = empty(&built);
    let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
    w.combat = true;
    for _ in 0..10 {
        w.game_time += 50;
        guard.call(&mut w, "critter_p_proc");
    }
    assert_eq!(attacks(&w), []);
    w.combat = false;
    w.game_time += 50;
    guard.call(&mut w, "critter_p_proc");
    assert_eq!(attacks(&w).len(), 1, "one shot, none made up for");
}

#[test]
fn a_repeating_harmless_package_goes_on_and_breaks_nothing() {
    let built = world(
        "RtBusRef.DamageObject 0\n",
        Some(Shooting {
            family: "2ha",
            flags: 0x100,
            bursts: None,
            shots: (5, 8),
            ..PLAIN
        }),
    );
    let mut w = empty(&built);
    let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
    for _ in 0..100 {
        w.game_time += 10;
        guard.call(&mut w, "critter_p_proc");
    }
    let seen = attacks(&w);
    assert!((30..=36).contains(&seen.len()), "{}", seen.len());
    assert!(seen.iter().all(|a| a.1 == BURST), "the burst is one");
    assert_eq!(w.globals[damage(&built)], 0);
}

#[test]
fn a_person_is_shot_at_only_when_nothing_can_happen_to_them() {
    let slot = |flags| {
        let built = world(
            "",
            Some(Shooting {
                at: f::R_MERCHANT,
                flags,
                ..PLAIN
            }),
        );
        let slot = built.module.runs[&key(f::GUARD)].slots[0].clone();
        (slot.runner, slot.fallback.is_some())
    };
    assert_eq!(slot(0), (Runner::Wait, true));
    assert_eq!(slot(0x100), (Runner::Shoot, false));
}

#[test]
fn a_script_asks_for_shots_and_they_come_once() {
    let call = "if s == 0\nset s to 1\n\
                RtGuardRef.UseWeapon RtRifle RtGuardRef RtBusRef 3 0 0 0 0\nendif\n";
    let built = world(call, None);
    let (mut w, mut merchant) = built.run_merchant();
    built.tick(&mut w, &mut merchant);
    let asked = built.global(&av_global(&key(f::R_GUARD), SHOT_AV));
    assert_eq!(w.globals[asked], SHOT_UNIT + 3);
    let globals = w.globals.clone();

    let run = |late: i32| {
        let mut w = empty(&built);
        w.globals = globals.clone();
        w.game_time = 100 + late;
        let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
        for _ in 0..20 {
            w.game_time += 5;
            guard.call(&mut w, "critter_p_proc");
        }
        (
            attacks(&w).len(),
            w.globals[damage(&built)],
            w.globals[asked],
        )
    };
    assert_eq!(run(0), (3, 150, 0));
    assert_eq!(run(5_000), (0, 0, 0), "nobody was there: forgotten");
}

#[test]
fn a_call_at_a_person_who_may_be_hurt_is_counted_as_dropped() {
    let built = world(
        "RtGuardRef.UseWeapon RtRifle RtGuardRef RtMerchantRef 1 0 0 0 0\n",
        None,
    );
    assert!(built.module.shots.is_empty());
    assert!(
        built.fallbacks().iter().any(|r| r.contains("UseWeapon")),
        "{:?}",
        built.fallbacks()
    );
}

/// Nothing breaks it: it is whole for good, keeps nothing and has no clock.
#[test]
fn a_thing_nobody_breaks_is_only_answered_for() {
    let built = world(
        "set RtResult to 7 + RtGuardRef.GetDestroyed + RtMarkerRef.GetDestructionStage\n",
        None,
    );
    let (mut w, mut merchant) = built.run_merchant();
    built.tick(&mut w, &mut merchant);
    assert_eq!(w.globals[built.result(1)], 7);
    assert_eq!(
        built.module.breakables.keys().collect::<Vec<_>>(),
        [&key(R_BUS), &key(R_BUS2)],
        "the buses hit themselves when used"
    );
    assert!(!built.has_global(&av_global(&key(R_BUS), DAMAGE_AV)));
}

/// A package condition on a thing's state (New Vegas's Kimball flees by the
/// state of his vertibird).
#[test]
fn a_package_waits_for_a_thing_to_be_destroyed() {
    let destroyed = SourceCondition::literal(203, "==", 1.0).on(2, Some(key(R_BUS)));
    let built = world(
        "RtBusRef.DamageObject 1\n",
        Some(Shooting {
            flags: 0x100,
            conditions: vec![destroyed],
            ..PLAIN
        }),
    );
    let mut w = empty(&built);
    let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
    let mut seen = |w: &mut World, taken: i32| {
        w.globals[damage(&built)] = taken;
        for _ in 0..20 {
            w.game_time += 10;
            guard.call(w, "critter_p_proc");
        }
        attacks(w).len()
    };
    assert_eq!(seen(&mut w, 374), 0);
    assert_eq!(seen(&mut w, 375), 4);
}

/// Liberty Prime's packages shoot at markers beside the buses in his way.
#[test]
fn a_shot_at_a_marker_hits_the_thing_beside_it() {
    let built = world(
        "",
        Some(Shooting {
            at: R_MARK,
            ..PLAIN
        }),
    );
    let aim = built.module.runs[&key(f::GUARD)].slots[0].aim.as_ref();
    assert_eq!(aim.unwrap().breaks, Some((key(R_BUS2), 50)));
    let mut w = empty(&built);
    let mut guard = Running::new(&built, &mut w, "critter", f::GUARD, object(f::R_GUARD));
    for _ in 0..30 {
        w.game_time += 5;
        guard.call(&mut w, "critter_p_proc");
    }
    assert_eq!(attacks(&w).len(), 4);
    let taken = built.global(&av_global(&key(R_BUS2), DAMAGE_AV));
    assert_eq!(w.globals[taken], 200);
}

/// The merchant's blocks for who hits him.
const HIT_BY_GUARD: &str = "set s to 0\nend\n\
     begin OnHit RtGuardRef\nset RtResult to RtResult + 1\n\
     if RtResult == 2\nKillActor RtGuardRef 1 2\nendif\nend\n\
     begin OnHit Player\nset RtResult2 to 9\n";

/// Every shot hits, and does no damage.
const SURE_HARMLESS: u32 = 0x101;

fn at_merchant(flags: u32, bursts: u16) -> Option<Shooting> {
    Some(Shooting {
        at: f::R_MERCHANT,
        flags,
        bursts: Some(bursts),
        shots: (1, 1),
        ..PLAIN
    })
}

/// Lets the guard act for a while; his shots, and what the merchant is told.
fn guard_acts(built: &Built, w: &mut World) -> (usize, Vec<i32>) {
    // The persons' objects, as the map script exports them.
    for (k, form) in built.module.refs.keys().enumerate() {
        let mut both = [f::R_MERCHANT, f::R_GUARD].into_iter();
        if let Some(r) = both.find(|r| key(*r) == *form) {
            let name = format!("r{}", k + 1).into_bytes();
            w.exports.insert(name, object(r) as i32);
        }
    }
    let mut guard = Running::new(built, w, "critter", f::GUARD, object(f::R_GUARD));
    for _ in 0..30 {
        w.game_time += 10;
        guard.call(w, "critter_p_proc");
    }
    let merchant = object(f::R_MERCHANT) as i32;
    let told = w.calls_of("add_timer_event").into_iter();
    let told = told.filter(|t| t[0] == merchant).map(|t| t[2]).collect();
    (attacks(w).len(), told)
}

#[test]
fn a_shot_that_hits_a_person_runs_his_block_for_the_shooter_once_a_shot() {
    let built = world(HIT_BY_GUARD, at_merchant(SURE_HARMLESS, 3));
    let mut w = empty(&built);
    let (shots, told) = guard_acts(&built, &mut w);
    assert_eq!((shots, told.len()), (3, 3), "each shot tells him once");
    let id = object(f::R_MERCHANT);
    let mut merchant = Running::new(&built, &mut w, "critter", f::MERCHANT, id);
    w.source_obj = rt_support::DUDE;
    let result = |w: &World| (w.globals[built.result(1)], w.globals[built.result(2)]);
    merchant.call_with(&mut w, "timed_event_p_proc", told[0]);
    assert_eq!(result(&w), (1, 0), "the guard's block, not the player's");
    assert_eq!(w.calls_of("kill_critter").len(), 0);
    merchant.call_with(&mut w, "timed_event_p_proc", told[1]);
    assert_eq!(result(&w), (2, 0));
    assert_eq!(w.calls_of("kill_critter").len(), 1, "the block kills him");
}

#[test]
fn a_shot_that_may_hurt_is_made_only_for_a_block_that_waits_for_it() {
    let built = world(HIT_BY_GUARD, at_merchant(1, 1));
    assert_eq!(guard_acts(&built, &mut empty(&built)).0, 1);
    for (block, flags) in [
        (
            "set s to 0\nend\nbegin OnHit Player\nset RtResult2 to 9\n",
            1,
        ),
        ("set s to 0\n", 1),
        (HIT_BY_GUARD, 0),
    ] {
        let built = world(block, at_merchant(flags, 1));
        let (shots, told) = guard_acts(&built, &mut empty(&built));
        assert_eq!((shots, told.len()), (0, 0), "{flags}: {block}");
        let named = |d: &&transpile::diag::Diag| {
            d.category.told()
                && d.message.contains("1 packages shoot at a person")
                && d.message.contains("RtShoot")
        };
        assert_eq!(built.module.diagnostics.iter().filter(named).count(), 1);
    }
    // One that does no damage and hits nobody's block is a gesture still.
    let built = world("set s to 0\n", at_merchant(SURE_HARMLESS, 1));
    let (shots, told) = guard_acts(&built, &mut empty(&built));
    assert_eq!((shots, told.len()), (1, 0));
}

#[test]
fn nobody_shoots_at_the_dead_or_blind_when_the_record_holds_fire() {
    let holds = SURE_HARMLESS | 0x100_0000;
    let pair = (object(f::R_GUARD), object(f::R_MERCHANT));
    for (flags, shots) in [(holds, 0), (SURE_HARMLESS, 1)] {
        let built = world(HIT_BY_GUARD, at_merchant(flags, 1));
        let mut w = empty(&built);
        w.unseen.insert(pair);
        assert_eq!(guard_acts(&built, &mut w).0, shots);
    }
    let built = world(HIT_BY_GUARD, at_merchant(SURE_HARMLESS, 3));
    let mut w = empty(&built);
    w.objects.get_mut(&pair.1).unwrap().damage = 1;
    assert_eq!(guard_acts(&built, &mut w).0, 0);
}

#[test]
fn a_package_ends_when_the_one_it_shoots_at_is_dead_and_waits_for_one_who_is_away() {
    let shooting = || {
        at_merchant(SURE_HARMLESS, 3).map(|s| Shooting {
            shots: (3, 3),
            ended: "set RtResult to RtResult + 1",
            ..s
        })
    };
    let built = world(HIT_BY_GUARD, shooting());
    let merchant = object(f::R_MERCHANT);
    let ended = |w: &World| w.globals[built.result(1)];
    // Alive and there: all three bursts, then the end, once.
    let mut w = empty(&built);
    assert_eq!((guard_acts(&built, &mut w).0, ended(&w)), (9, 1));
    // Dead before the last of them: no shot more, and the end all the same.
    let mut w = empty(&built);
    w.objects.get_mut(&merchant).unwrap().damage = 1;
    assert_eq!((guard_acts(&built, &mut w).0, ended(&w)), (0, 1));
    // Not here: the package waits for him.
    let mut w = empty(&built);
    w.hidden.insert(merchant);
    assert_eq!((guard_acts(&built, &mut w).0, ended(&w)), (0, 0));
}

const BUNCH: u32 = 0x920;
const BLAST: u32 = 0x921;
/// An explosion that does no damage, and one nobody sees or hears either.
const FLASH: u32 = 0x922;
const PUSH: u32 = 0x923;
/// One that does others more than the player when a script makes it.
const HARSH: u32 = 0xEEE;
/// Bunches of grenades in a row, three hexes from one to the next, the last
/// five: the reference, the world object, the steps from the first.
const BUNCHES: [(u32, u32, i32); 4] = [
    (R_BUS, O_BUS, 0),
    (0xC20, 62, 3),
    (0xC21, 63, 6),
    (0xC22, 64, 11),
];

/// Bunches without a script, of 20 health: hurt, one loses a point a second,
/// and at 15 it explodes, four hexes wide, and is gone.
fn bunches() -> Built {
    bunches_and(0)
}

/// [`bunches`], and `more` of them on the other side, one beside the other:
/// each sets off eight.
fn bunches_and(more: i32) -> Built {
    bunches_by("RtBusRef.DamageObject 5\n", more)
}

/// [`bunches_and`], and what the merchant does; a marker stands one hex before
/// the first bunch.
fn bunches_by(merchant: &str, more: i32) -> Built {
    bunches_with(merchant, more, |_| ())
}

/// [`bunches_by`], with the places changed at the end.
fn bunches_with(merchant: &str, more: i32, change: impl FnOnce(&mut SimSlice)) -> Built {
    world_with(merchant, None, |source, slice| {
        for (form, sig, name) in [
            (BLAST, "EXPL", "RtBlast"),
            (FLASH, "EXPL", "RtFlash"),
            (PUSH, "EXPL", "RtPush"),
            (HARSH, "EXPL", "RtHarsh"),
            (R_MARK, "REFR", "RtMarkRef"),
        ] {
            source.names.push(SourceName {
                form: key(form),
                sig: sig.to_owned(),
                editor_id: name.to_owned(),
            });
        }
        source.names.sort();
        for (form, noticed) in [(FLASH, true), (PUSH, false)] {
            let blast = Blast {
                units: 450,
                radius: 4,
                noticed,
                ..Blast::default()
            };
            source.blasts.insert(key(form), blast);
        }
        let harsh = Blast {
            units: 450,
            damage: 100,
            radius: 4,
            people: [20, 40],
            others: Some([100, 100]),
            noticed: true,
        };
        source.blasts.insert(key(HARSH), harsh);
        // Its list of forms says that the merchant's script has to do with
        // a quest.
        if merchant.contains(";quest") {
            let script = source.scripts.get_mut(&key(f::MERCHANT_SCRIPT)).unwrap();
            script.body.references.push(key(f::QUEST));
        }
        let mut objects = slice.placement.objects.iter_mut();
        let mark = objects.find(|o| o.reference == Some(key(R_MARK))).unwrap();
        mark.hex = HexGrid::step(BUS_HEX, 4, 1).unwrap() as u32;
        let stage = |percent, flags, explosion| Stage {
            percent,
            number: 100 - percent,
            flags,
            self_damage: 1,
            explosion,
        };
        source.destruction.insert(
            key(BUNCH),
            Destruction {
                health: 20,
                stages: vec![stage(98, 1, None), stage(75, 7, Some(key(BLAST)))],
            },
        );
        source.blasts.insert(
            key(BLAST),
            Blast {
                units: 450,
                damage: 100,
                radius: 4,
                people: [20, 40],
                others: None,
                noticed: true,
            },
        );
        source.bases.insert(
            key(BUNCH),
            SourceBase {
                sig: "ACTI".to_owned(),
                editor_id: Some("RtBunch".to_owned()),
                script: None,
            },
        );
        let like = source.refs[&key(R_BUS)].clone();
        let mut placed = slice.placement.objects.clone();
        placed.retain(|o| o.reference == Some(key(R_BUS)));
        slice.placement.objects.retain(|o| {
            let buses = [Some(key(R_BUS)), Some(key(R_BUS2))];
            !buses.contains(&o.reference)
        });
        let all = BUNCHES.map(|(form, id, steps)| (form, id, 1, steps));
        let more = (0..more).map(|n| (0xD00 + n as u32, 100 + n as u32, 4, 1 + n));
        for (form, id, way, steps) in all.into_iter().chain(more) {
            let row = SourceRef {
                base: Some(key(BUNCH)),
                editor_id: like.editor_id.clone().filter(|_| form == R_BUS),
                ..like.clone()
            };
            source.refs.insert(key(form), row);
            source.ref_bases.insert(key(form), key(BUNCH));
            slice.placement.objects.push(PlacedObject {
                hex: HexGrid::step(BUS_HEX, way, steps).unwrap() as u32,
                object_id: Some(id),
                reference: Some(key(form)),
                base: Some(key(BUNCH)),
                ..placed[0].clone()
            });
        }
        change(slice);
    })
}

/// The bunches in the world, `hero` hexes from the first the player.
fn rigged(built: &Built, hero: i32) -> (World, Vec<Running>) {
    let mut w = World::new(&built.module, 0);
    w.rng = Some(7);
    for (_, id, steps) in BUNCHES {
        let hex = HexGrid::step(BUS_HEX, 1, steps).unwrap();
        let thing = rt_support::Obj {
            pid: 0x0200_0060,
            hex,
            ..rt_support::Obj::default()
        };
        w.objects.insert(id, thing);
    }
    w.objects.get_mut(&rt_support::DUDE).unwrap().hex = HexGrid::step(BUS_HEX, 4, hero).unwrap();
    let running = BUNCHES
        .iter()
        .map(|(_, id, _)| Running::new(built, &mut w, "object", BUNCH, *id))
        .collect();
    (w, running)
}

#[test]
fn a_stage_that_explodes_hurts_who_is_near_and_sets_off_the_next() {
    let built = bunches();
    let state = |w: &World, form| w.globals[built.global(&av_global(&key(form), DAMAGE_AV))];
    assert!(
        !built.has_global(&av_global(&key(0xC22), DAMAGE_AV)),
        "no explosion reaches the last"
    );
    for (hero, share) in [(0, 5), (3, 2), (5, 0)] {
        let (mut w, mut running) = rigged(&built, hero);
        // A blow stops at the first stage, a point; four seconds more.
        w.globals[damage(&built)] = 1;
        for _ in 0..3 {
            running[0].call(&mut w, "timed_event_p_proc");
        }
        assert!(w.calls_of("critter_damage").is_empty(), "not yet");
        for _ in 0..3 {
            running[0].call(&mut w, "timed_event_p_proc");
        }
        let hurt = w.calls_of("critter_damage");
        let mine: Vec<_> = hurt
            .iter()
            .filter(|c| c[0] == rt_support::DUDE as i32)
            .collect();
        assert_eq!(mine.len(), usize::from(share > 0), "{hurt:?}");
        for c in mine {
            assert!((20 * share / 5..=40 * share / 5).contains(&c[1]), "{c:?}");
            assert_eq!(c[2], 6);
        }
        assert_eq!(w.calls_of("explosion").len(), 1, "once");
        let gone = w.calls_of("set_obj_visibility");
        assert_eq!(gone, [[O_BUS as i32, 1]], "and it is gone");
        assert_eq!(state(&w, 0xC20), 1, "the next has its blow");
        assert_eq!(state(&w, 0xC21), 0, "the one after not yet");
        for _ in 0..6 {
            running[1].call(&mut w, "timed_event_p_proc");
        }
        assert_eq!(w.calls_of("explosion").len(), 2);
        assert_eq!(state(&w, 0xC21), 1);
    }
}

#[test]
fn one_program_has_room_for_the_neighbours_of_many_things() {
    let built = bunches_and(60);
    let (mut w, mut running) = rigged(&built, 0);
    w.globals[damage(&built)] = 1;
    for _ in 0..6 {
        running[0].call(&mut w, "timed_event_p_proc");
    }
    assert_eq!(w.calls_of("explosion").len(), 1);
}

#[test]
fn a_hidden_thing_does_not_explode() {
    let built = bunches();
    let (mut w, mut running) = rigged(&built, 0);
    w.hidden.insert(O_BUS);
    w.globals[damage(&built)] = 1;
    for _ in 0..8 {
        running[0].call(&mut w, "timed_event_p_proc");
    }
    assert!(w.calls_of("explosion").is_empty());
    assert!(w.calls_of("critter_damage").is_empty());
}

/// The merchant runs `script` once with the hero `hero` hexes from the marker:
/// the picture's operands, and what the hero took.
fn merchant_blasts(script: &str, hero: i32, map: i32) -> (Built, World, Vec<Vec<i32>>) {
    let (built, w) = merchant_blasts_in(script, hero, map, |_, _| ());
    let mut hurt = w.calls_of("critter_damage");
    hurt.retain(|c| c[0] == rt_support::DUDE as i32);
    (built, w, hurt)
}

/// [`merchant_blasts`] in a world `more` has added to, told the marker's hex.
fn merchant_blasts_in(
    script: &str,
    hero: i32,
    map: i32,
    more: impl FnOnce(&mut World, i32),
) -> (Built, World) {
    let built = bunches_by(&format!("if s == 0\nset s to 1\n{script}\nendif\n"), 0);
    let (mut w, mut merchant) = built.run_merchant();
    w.rng = Some(7);
    w.map_index = map;
    let mark = HexGrid::step(BUS_HEX, 4, 1).unwrap();
    w.objects.get_mut(&rt_support::DUDE).unwrap().hex = HexGrid::step(mark, 4, hero).unwrap();
    more(&mut w, mark);
    built.tick(&mut w, &mut merchant);
    built.tick(&mut w, &mut merchant);
    (built, w)
}

fn person(hex: i32) -> rt_support::Obj {
    rt_support::Obj {
        pid: 0x0100_0050,
        hex,
        ..rt_support::Obj::default()
    }
}

/// Mabel's oven has a hidden copy of a neighbour five hexes off.
#[test]
fn an_explosion_does_not_reach_who_is_hidden() {
    let script = "RtMarkRef.PlaceAtMe RtBlast 1";
    let (_, w) = merchant_blasts_in(script, 9, 1, |w, mark| {
        for id in [300, 301] {
            w.objects.insert(id, person(mark));
        }
        w.hidden.insert(300);
    });
    let hurt: Vec<i32> = w.calls_of("critter_damage").iter().map(|c| c[0]).collect();
    assert_eq!(hurt, [301], "the one beside it who is there");
}

#[test]
fn a_thing_that_is_switched_off_takes_no_blow() {
    let built = |off: bool| {
        let script = "if s == 0\nset s to 1\nRtMarkRef.PlaceAtMe RtBlast 1\nendif\n";
        let built = bunches_with(script, 0, |slice| {
            for o in &mut slice.placement.objects {
                o.hidden |= o.reference == Some(key(R_BUS));
            }
        });
        let (mut w, mut merchant) = built.run_merchant();
        let bunch = rt_support::Obj {
            pid: 0x0200_0060,
            hex: BUS_HEX,
            ..rt_support::Obj::default()
        };
        w.objects.insert(O_BUS, bunch);
        if off {
            w.hidden.insert(O_BUS);
        }
        built.tick(&mut w, &mut merchant);
        assert_eq!(w.calls_of("explosion").len(), 1);
        w.globals[damage(&built)]
    };
    assert_eq!((built(true), built(false)), (0, 1));
}

/// Kimball among the crowd: nobody is passed over for those who stand nearer.
#[test]
fn an_explosion_a_script_makes_finds_everybody_in_a_crowd() {
    let script = "RtMarkRef.PlaceAtMe RtBlast 1";
    let (_, w) = merchant_blasts_in(script, 9, 1, |w, mark| {
        for n in 0..40 {
            w.objects.insert(300 + n, person(mark));
        }
        let edge = HexGrid::step(mark, 4, 4).unwrap();
        w.objects.insert(340, person(edge));
    });
    let hurt: std::collections::BTreeSet<i32> =
        w.calls_of("critter_damage").iter().map(|c| c[0]).collect();
    assert_eq!(hurt.len(), 41);
    assert!(hurt.contains(&340), "the farthest too");
}

#[test]
fn an_explosion_a_script_makes_hurts_who_is_near_its_place() {
    let mark = HexGrid::step(BUS_HEX, 4, 1).unwrap();
    for (hero, share) in [(0, 5), (3, 2), (5, 0)] {
        let (built, w, hurt) = merchant_blasts("RtMarkRef.PlaceAtMe RtBlast 1", hero, 1);
        assert_eq!(w.calls_of("explosion"), [[mark, 0, 0]], "once, there");
        assert_eq!(hurt.len(), usize::from(share > 0), "{hurt:?}");
        for c in hurt {
            assert!((20 * share / 5..=40 * share / 5).contains(&c[1]), "{c:?}");
            assert_eq!(c[2], 6);
        }
        // The first bunch is a hex off, the second four, the third seven.
        let state = |form| w.globals[built.global(&av_global(&key(form), DAMAGE_AV))];
        assert_eq!((state(R_BUS), state(0xC20), state(0xC21)), (1, 1, 0));
    }
    // At a person: where he is now.
    let (_, w, hurt) = merchant_blasts("player.PlaceAtMe RtBlast 1", 9, 1);
    let hero = w.objects[&rt_support::DUDE].hex;
    assert_eq!(w.calls_of("explosion"), [[hero, 0, 0]]);
    assert_eq!(hurt.len(), 1);
}

/// The table's `quest_blast_scale`: the player takes what he always takes,
/// and a trap or a creature that has to do with no quest does nobody more.
#[test]
fn a_quests_explosion_does_others_more() {
    let hurt = |script: &str| {
        let (_, w) = merchant_blasts_in(script, 0, 1, |w, mark| {
            w.objects.insert(300, person(mark));
        });
        let calls = w.calls_of("critter_damage");
        let of = |who: i32| calls.iter().find(|c| c[0] == who).unwrap()[1];
        (of(300), of(rt_support::DUDE as i32))
    };
    let usual = 20..=40;
    let (other, hero) = hurt("RtMarkRef.PlaceAtMe RtHarsh 1 ;quest");
    assert_eq!(other, 100);
    assert!(usual.contains(&hero), "{hero}");
    let (other, hero) = hurt("RtMarkRef.PlaceAtMe RtHarsh 1");
    assert!(
        usual.contains(&other) && usual.contains(&hero),
        "{other} {hero}"
    );
}

#[test]
fn an_explosion_a_script_makes_waits_for_the_end_of_the_block() {
    // Mabel's oven: the block says after the call what her death asks for.
    let after = "RtMarkRef.PlaceAtMe RtBlast 1\nset RtResult to 5\nreturn";
    let (built, w, hurt) = merchant_blasts(after, 0, 1);
    assert_eq!(hurt.len(), 1, "also past a return");
    assert_eq!(w.globals[built.result(1)], 5);
    let result = built.result(1) as i32;
    let said = w
        .calls
        .iter()
        .position(|(name, ops)| name == "set_global_var" && *ops == [result, 5]);
    let blast = w.calls.iter().position(|(name, _)| name == "explosion");
    assert!(said.is_some() && said < blast, "the block came first");
}

#[test]
fn an_explosion_elsewhere_or_without_damage_hurts_nobody() {
    let mark = HexGrid::step(BUS_HEX, 4, 1).unwrap();
    let (_, w, hurt) = merchant_blasts("RtMarkRef.PlaceAtMe RtBlast 1", 0, 2);
    assert!(w.calls_of("explosion").is_empty(), "the place is not here");
    assert!(hurt.is_empty());
    let (_, w, hurt) = merchant_blasts("RtMarkRef.PlaceAtMe RtFlash 1", 0, 1);
    assert_eq!(w.calls_of("explosion"), [[mark, 0, 0]], "a picture");
    assert!(hurt.is_empty());
    let (_, w, hurt) = merchant_blasts("RtMarkRef.PlaceAtMe RtPush 1", 0, 1);
    assert!(w.calls_of("explosion").is_empty(), "it only pushes");
    assert!(hurt.is_empty());
}

/// A variable may name any of many things, and the blow is written for each of
/// them: they take the same few temporaries, one after another (vertibirds and
/// bear traps ran into the limit of 160).
#[test]
fn a_blow_at_one_of_many_things_needs_no_more_room() {
    const MANY: u32 = 70;
    let mut source = String::new();
    for n in 0..MANY {
        source += &format!("if s == {n}\nset r to RtMany{n}\nRtMany{n}.DamageObject 1\nendif\n");
    }
    source += "r.DamageObject 200\n";
    let built = world_with(&source, None, |source, slice| {
        let own = source.scripts.values_mut();
        for script in own.filter(|s| s.editor_id.as_deref() == Some("RtMerchantScript")) {
            let text = &mut script.body.source;
            *text = text.replacen("short s\n", "short s\nref r\n", 1);
        }
        let like = source.refs[&key(R_BUS)].clone();
        let placed = slice.placement.objects.iter();
        let object = placed.clone().find(|o| o.reference == Some(key(R_BUS)));
        let object = object.expect("the bus").clone();
        for n in 0..MANY {
            let form = key(0x2000 + n);
            source.names.push(SourceName {
                form: form.clone(),
                sig: "REFR".to_owned(),
                editor_id: format!("RtMany{n}"),
            });
            source.refs.insert(form.clone(), like.clone());
            source.ref_bases.insert(form.clone(), key(BUS));
            slice.placement.objects.push(PlacedObject {
                hex: 5_020 + 2 * n,
                object_id: Some(200 + n),
                reference: Some(form),
                ..object.clone()
            });
        }
        source.names.sort();
    });
    assert!(
        built.out.plan.fallbacks.is_empty(),
        "{:?}",
        built.out.plan.fallbacks
    );
    let one_of_them = av_global(&key(0x2000 + MANY - 1), DAMAGE_AV);
    assert!(built.has_global(&one_of_them), "all of them can be hit");
    let most = built.out.plan.programs.iter().map(|p| p.size.held).max();
    assert!(most.is_some_and(|m| m < 60), "{most:?}");
}

/// A companion of New Vegas's (contracts 14.225): what would be left of the
/// blow behind his armour (5 and 5 per cent here) leaves him one hit point.
#[test]
fn an_explosion_leaves_a_companion_one_hit_point() {
    let script = "SetPlayerTeammate 1\nRtMarkRef.PlaceAtMe RtBlast 1";
    for (hp, travels, bypass) in [(9, true, true), (9, false, false), (60, true, false)] {
        let (_, w) = merchant_blasts_in(script, 9, 1, |w, mark| {
            w.objects.insert(300, person(mark));
            w.hp_now.insert(300, hp);
            if travels {
                w.party.insert(300);
            }
        });
        let hurt = w.calls_of("critter_damage");
        let his = hurt.iter().find(|c| c[0] == 300).expect("he is hurt");
        assert_eq!(his[2] & 0x100 != 0, bypass, "{his:?}");
        assert_eq!(w.hp_now[&300] == 1, bypass, "{his:?}");
        assert_eq!(w.hp_now[&300] > 0, travels, "{his:?}");
    }
}
