//! What the layer answers from the records themselves (contracts 14.85):
//! the player's race, actor values it keeps nothing of, and
//! `IsPlayerInRegion`. Everything is invented.

mod rt_support;

use rt_support::{Built, DUDE, MAP, f, key, object};
use transpile::ir::{AiData, RecordStats, Region};
use transpile::lowered::CellFact;
use transpile::source::{SimSource, SourceName};

const RACE_A: u32 = 0x900;
const RACE_B: u32 = 0x901;
const REGION: u32 = 0x902;
const WORLD: u32 = 0x903;
const CELL_A: u32 = 0x904;
const CELL_B: u32 = 0x905;

fn name(s: &mut SimSource, form: u32, sig: &str, editor_id: &str) {
    s.names.push(SourceName {
        form: key(form),
        sig: sig.to_owned(),
        editor_id: editor_id.to_owned(),
    });
    s.names.sort();
}

/// Runs the merchant once and returns `RtResult`.
fn result(built: &Built, edit: impl FnOnce(&mut rt_support::World)) -> i32 {
    let (mut world, mut merchant) = built.run_merchant();
    // The named objects' exports (`r1`, `r2`), as the engine sets them.
    for (i, r) in [f::R_MERCHANT, f::R_GUARD].into_iter().enumerate() {
        let name = format!("r{}", i + 1).into_bytes();
        world.exports.insert(name, object(r) as i32);
    }
    edit(&mut world);
    built.tick(&mut world, &mut merchant);
    world.globals[built.result(1)]
}

fn races(script: &str) -> Built {
    rt_support::build_with(script, |s, _| {
        name(s, RACE_A, "RACE", "RtRaceA");
        name(s, RACE_B, "RACE", "RtRaceB");
        s.player_race = Some(key(RACE_A));
    })
}

#[test]
fn the_players_race_is_his_base_records() {
    let built = races(
        "set RtResult to 0\n\
         if GetPCIsRace RtRaceA == 1\nset RtResult to RtResult + 1\nendif\n\
         if GetPCIsRace RtRaceB == 1\nset RtResult to RtResult + 10\nendif\n\
         if Player.GetIsRace RtRaceA == 1\nset RtResult to RtResult + 100\nendif\n",
    );
    assert_eq!(result(&built, |_| {}), 101, "{:?}", built.fallbacks());
}

fn figures(script: &str) -> Built {
    rt_support::build_with(script, |s, _| {
        s.record_stats.insert(
            key(f::GUARD),
            RecordStats {
                fatigue: 50,
                speed: 90,
            },
        );
        s.actors.get_mut(&key(f::GUARD)).expect("the guard").ai = Some(AiData {
            aggression: 2,
            confidence: 3,
            assistance: 1,
            ..AiData::default()
        });
    })
}

#[test]
fn fatigue_is_the_records_and_nothing_when_knocked_out() {
    let built = figures(
        "set RtResult to RtGuardRef.GetAV Fatigue\n\
         if RtGuardRef.GetBaseActorValue Fatigue == 50\nset RtResult to RtResult + 1000\nendif\n",
    );
    assert_eq!(result(&built, |_| {}), 1050, "{:?}", built.fallbacks());
    // `critter_state` bit 1: dead or knocked out.
    let down = result(&built, |w| {
        w.objects
            .get_mut(&object(f::R_GUARD))
            .expect("guard")
            .damage = 1;
    });
    assert_eq!(down, 1000);
    // Nobody of his on this map: the record's figure.
    let away = result(&built, |w| {
        w.exports.insert(b"r2".to_vec(), 0);
    });
    assert_eq!(away, 1050);
}

#[test]
fn ai_data_and_speed_are_the_records() {
    let built = figures(
        "set RtResult to RtGuardRef.GetAV SpeedMult * 1000 + RtGuardRef.GetAV Aggression * 100 \
         + RtGuardRef.GetAV Confidence * 10 + RtGuardRef.GetAV Assistance\n",
    );
    assert_eq!(result(&built, |_| {}), 90_231, "{:?}", built.fallbacks());
}

/// A region over the cells with grid x 0 and 1, in a world of two cells.
fn region(script: &str, grid_a: [i32; 2], split: bool) -> Built {
    rt_support::build_with(script, |s, facts| {
        name(s, REGION, "REGN", "RtRegion");
        s.regions.insert(
            key(REGION),
            Region {
                worldspace: key(WORLD),
                areas: vec![vec![[0, 0], [8192, 0], [8192, 4096], [0, 4096]]],
            },
        );
        s.cell_grids.insert(key(CELL_A), grid_a);
        s.cell_grids.insert(key(CELL_B), [5, 5]);
        let outside = CellFact {
            worldspace: Some(key(WORLD)),
            ..CellFact::default()
        };
        facts.cells.insert(key(CELL_A), outside.clone());
        facts.cells.insert(key(CELL_B), outside);
        facts.map_cells.insert(MAP.to_owned(), [key(CELL_A)].into());
        if split {
            facts.cell_hexes.insert(
                MAP.to_owned(),
                [
                    (key(CELL_A), vec![[0, 19_999]]),
                    (key(CELL_B), vec![[20_000, 39_999]]),
                ]
                .into_iter()
                .collect(),
            );
        }
    })
}

const IN_REGION: &str = "set RtResult to 0\n\
    if IsPlayerInRegion RtRegion == 0\nset RtResult to 7\nendif\n\
    if IsPlayerInRegion RtRegion == 1\nset RtResult to RtResult + 1\nendif\n";

#[test]
fn a_region_is_asked_by_the_cells_place_on_the_grid() {
    assert_eq!(result(&region(IN_REGION, [1, 0], false), |_| {}), 1);
    assert_eq!(result(&region(IN_REGION, [2, 0], false), |_| {}), 7);
}

#[test]
fn a_map_of_several_cells_asks_the_players_hex() {
    let built = region(IN_REGION, [0, 0], true);
    let at = |hex| {
        result(&built, |w| {
            w.objects.get_mut(&DUDE).expect("dude").hex = hex
        })
    };
    assert_eq!(at(100), 1, "{:?}", built.fallbacks());
    assert_eq!(at(30_000), 7);
}

#[test]
fn the_player_never_moves_into_a_new_space_while_a_script_runs() {
    let built = rt_support::build(
        "set RtResult to 0\n\
         if IsPlayerMovingIntoNewSpace == 0\nset RtResult to 5\nendif\n",
    );
    assert_eq!(result(&built, |_| {}), 5);
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.starts_with("IsPlayerMovingIntoNewSpace")),
        "{:?}",
        built.fallbacks()
    );
}
