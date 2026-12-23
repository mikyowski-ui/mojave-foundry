//! The parity scoreboard (`mojave-convert parity`, parity plan §3) on
//! synthetic data: each dimension's count, the readers it uses, and the
//! report's two files. No game data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use mojave_convert::parity::reach::{self, Elevation, MapGrid, Placement};
use mojave_convert::parity::score::{self, EndingRow};
use mojave_convert::parity::sources::{
    self, Bundles, MainQuests, MainQuestsOf, MirFacts, QuestInfo, RunSeen, StageInfo,
};
use mojave_convert::parity::{self, ALL, Dimension, Status, load};
use mojave_convert::route::{Exit, HEXES};
use mojave_convert::story::evidence::{
    EndingSeen, StageLog, StageReached, WatchEnding, parse_endgame,
};
use mojave_convert::world::voice::{
    WORLD_VOICE_SCHEMA_VERSION, WorldVoiceIndex, WorldVoicePluginCounts, WorldVoiceResponse,
};

fn row<'a>(d: &'a Dimension, file: &str, what: &str) -> &'a parity::Row {
    d.rows
        .iter()
        .find(|r| r.file == file && r.what.contains(what))
        .unwrap_or_else(|| panic!("no row {file} / {what} in {:#?}", d.rows))
}

fn part(r: &parity::Row, name: &str) -> u64 {
    r.score
        .parts
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no part {name} in {:?}", r.score.parts))
        .count
}

fn stage(index: i32, completes: bool) -> StageInfo {
    StageInfo { index, completes }
}

fn quest(form: &str, editor_id: &str, named: bool, stages: Vec<StageInfo>) -> QuestInfo {
    QuestInfo {
        form: form.to_owned(),
        editor_id: editor_id.to_owned(),
        name: named.then(|| format!("The {editor_id}")),
        objectives: u32::from(named),
        stages,
        ..QuestInfo::default()
    }
}

/// A base master and a DLC: a main chain of two quests joined by a
/// next-quest link, a side quest with no completing entry, a hidden
/// controller quest, and a DLC quest.
fn mir() -> MirFacts {
    let mut first = quest(
        "base.esm:000100",
        "MainOne",
        true,
        vec![stage(10, false), stage(20, false), stage(30, true)],
    );
    first.next = vec!["base.esm:000101".to_owned()];
    let second = quest(
        "base.esm:000101",
        "MainTwo",
        true,
        vec![stage(10, false), stage(50, true)],
    );
    let side = quest(
        "base.esm:000102",
        "Side",
        true,
        vec![stage(5, false), stage(9, false)],
    );
    let mut controller = quest("base.esm:000103", "Ctl", false, vec![stage(1, false)]);
    controller.next = vec!["base.esm:000100".to_owned()];
    let dlc = quest(
        "dlc.esm:000200",
        "DlcMain",
        true,
        vec![stage(10, false), stage(100, true)],
    );
    MirFacts {
        game: "falloutnv".to_owned(),
        files: vec!["base.esm".to_owned(), "dlc.esm".to_owned()],
        quests: vec![first, second, side, controller, dlc],
        infos: BTreeMap::from([
            ("base.esm".to_owned(), BTreeMap::from([(0, 5), (2, 3)])),
            ("dlc.esm".to_owned(), BTreeMap::from([(7, 2)])),
        ]),
        responses: BTreeMap::from([("base.esm".to_owned(), 9), ("dlc.esm".to_owned(), 2)]),
    }
}

fn run(played: bool, quests: &[(&str, &[i32])], completed: &[&str], endings: &[usize]) -> RunSeen {
    RunSeen {
        dir: "x".to_owned(),
        scenario: "s".to_owned(),
        game: "falloutnv".to_owned(),
        played,
        source: "stages.json",
        log: StageLog {
            played,
            reached: StageReached {
                quests: quests
                    .iter()
                    .map(|(q, s)| ((*q).to_owned(), s.to_vec()))
                    .collect(),
                completed: completed.iter().map(|c| (*c).to_owned()).collect(),
                endings: endings
                    .iter()
                    .map(|row| EndingSeen {
                        row: *row,
                        ..EndingSeen::default()
                    })
                    .collect(),
                ..StageReached::default()
            },
            ..StageLog::default()
        },
        fights: vec!["won".to_owned()],
    }
}

#[test]
fn dimension_1_counts_main_quest_stages_of_played_runs_only() {
    let mir = mir();
    let runs = vec![
        run(true, &[("MAINONE", &[10, 20])], &[], &[]),
        // A run with shortcuts reaches more, which does not count here.
        run(false, &[("MAINTWO", &[10, 50])], &[], &[]),
    ];
    // Provisional set: the visible quests a next-quest link joins (the
    // hidden controller is left out).
    let d = score::main_quest(&mir, None, &runs, true);
    assert_eq!(d.status, Status::Partial);
    let base = row(&d, "base.esm", "main-quest");
    assert_eq!((base.score.value, base.score.of), (Some(2), Some(5)));
    assert_eq!(base.score.percent, Some(40.0));
    assert_eq!(part(base, "MainOne (3 stages)"), 2);
    assert_eq!(row(&d, ALL, "main-quest").score.of, Some(5));
    // A list wins, per content file: the DLC's own main quest counts.
    let list = MainQuests {
        content: vec![
            MainQuestsOf {
                file: "Base.esm".to_owned(),
                main_quests: vec!["mainone".to_owned()],
            },
            MainQuestsOf {
                file: "dlc.esm".to_owned(),
                main_quests: vec!["DlcMain".to_owned()],
            },
        ],
    };
    let d = score::main_quest(&mir, Some(&list), &runs, true);
    assert_eq!(d.status, Status::Measured);
    assert_eq!(row(&d, "dlc.esm", "main-quest").score.of, Some(2));
    assert_eq!(row(&d, ALL, "main-quest").score.value, Some(2));
    assert_eq!(row(&d, ALL, "main-quest").score.of, Some(5));
    // No evidence: not measured, the denominator still given.
    let d = score::main_quest(&mir, Some(&list), &[], false);
    assert_eq!(d.status, Status::NotMeasured);
    let all = row(&d, ALL, "main-quest");
    assert_eq!((all.score.value, all.score.of), (None, Some(5)));
    assert!(all.score.note.is_some());
}

#[test]
fn dimension_2_counts_visible_quests_completed_played_and_with_shortcuts() {
    let mir = mir();
    let scenario = sources::scenario_info(
        "fnv_a.json",
        r#"{"name": "a", "steps": [
            {"do": "assert_quest_stage", "quest": "Side", "stage": 9, "compare": "ge"},
            {"do": "assert_quest_stage", "quest": "MainTwo", "stage": 50, "compare": "lt"}
        ]}"#,
    )
    .unwrap();
    let runs = vec![
        // Completed by its flags global.
        run(true, &[], &["MAINONE"], &[]),
        // Completed by its completing stage; Side by its last stage (no
        // completing entry in the data).
        run(false, &[("MAINTWO", &[50]), ("SIDE", &[9])], &[], &[]),
        // A completing stage of a hidden quest is not counted.
        run(false, &[("CTL", &[1])], &[], &[]),
    ];
    let d = score::quests_completable(&mir, &[scenario], &runs, true);
    let base = row(&d, "base.esm", "player-visible");
    assert_eq!((base.score.value, base.score.of), (Some(3), Some(3)));
    assert_eq!(part(base, "played"), 1);
    assert_eq!(part(base, "with shortcuts only"), 2);
    assert_eq!(
        part(base, "asserted complete by a scenario file (not run)"),
        1
    );
    assert_eq!(
        part(
            base,
            "no completing log entry in the data (last stage used)"
        ),
        1
    );
    let all = row(&d, ALL, "player-visible");
    assert_eq!((all.score.value, all.score.of), (Some(3), Some(4)));
    assert_eq!(
        score::quests_completable(&mir, &[], &[], false).status,
        Status::NotMeasured
    );
}

#[test]
fn dimension_3_counts_slides_earned_in_play_by_their_line_file() {
    let rows: Vec<EndingRow> = parse_endgame(
        "# global, value, art, narration\n40, 1, ends001, endn001\n40, 2, ends002, endn002\n\
         41, 1, ends003, endn003\n",
    )
    .into_iter()
    .zip(["base.esm", "base.esm", "dlc.esm"])
    .map(|(row, file)| EndingRow {
        row,
        file: file.to_owned(),
    })
    .collect();
    let runs = vec![run(true, &[], &[], &[2]), run(false, &[], &[], &[2, 3])];
    let files = mir().files;
    let d = score::endings(&files, "falloutnv", &rows, &runs, true);
    let base = row(&d, "base.esm", "ending");
    assert_eq!((base.score.value, base.score.of), (Some(1), Some(2)));
    let dlc = row(&d, "dlc.esm", "ending");
    assert_eq!((dlc.score.value, dlc.score.of), (Some(0), Some(1)));
    assert_eq!(part(dlc, "earned with shortcuts"), 1);
    assert_eq!(row(&d, ALL, "ending").score.value, Some(1));
    // Runs of the other game are not this world's.
    let mut other = run(true, &[], &[], &[1]);
    other.game = "fallout3".to_owned();
    let d = score::endings(&files, "falloutnv", &rows, &[other], true);
    assert_eq!(row(&d, ALL, "ending").score.value, Some(0));
}

const SETUP: &str = r#"{"name": "setup", "steps": [
    {"do": "teleport", "near": "base.esm:00a001"},
    {"do": "set_global", "global": "GVAR_X", "value": 1},
    {"do": "set_global", "global": "GVAR_Y", "value": 1},
    {"do": "walk", "near": "editor:Door"},
    {"do": "kill", "target": "base.esm:00a002"},
    {"do": "assert_zero_refusals"}
]}"#;

const DLC_SETUP: &str = r#"{"name": "dlc", "game": "fnv", "steps": [
    {"do": "teleport", "near": "DLC.esm:00b001"},
    {"do": "fight"},
    {"do": "assert_zero_refusals"}
]}"#;

const PLAYED: &str = r#"{"name": "played", "no_shortcuts": true, "steps": [
    {"do": "walk", "near": "base.esm:00a001"},
    {"do": "fight"},
    {"do": "assert_zero_refusals"}
]}"#;

fn scenarios() -> Vec<sources::ScenarioInfo> {
    vec![
        sources::scenario_info("fnv_setup.json", SETUP).unwrap(),
        sources::scenario_info("fnv_dlc.json", DLC_SETUP).unwrap(),
        sources::scenario_info("fnv_played.json", PLAYED).unwrap(),
        // Another game's file is not counted.
        sources::scenario_info("fo3_setup.json", SETUP).unwrap(),
    ]
}

#[test]
fn dimension_4_counts_shortcuts_by_kind_outside_the_played_runs() {
    let s = scenarios();
    assert_eq!(s[0].game.as_deref(), Some("fnv"), "from the file name");
    assert!(s[2].played);
    assert_eq!(
        s[1].files.iter().collect::<Vec<_>>(),
        ["dlc.esm"],
        "form keys name their file, any case"
    );
    let d = score::shortcuts(&mir().files, "falloutnv", &s);
    assert_eq!(d.status, Status::Measured);
    let base = row(&d, "base.esm", "shortcut");
    assert_eq!((base.score.value, base.score.of), (Some(4), Some(6)));
    assert_eq!(part(base, "scenario files"), 1);
    assert_eq!(part(base, "set_global"), 2);
    assert_eq!(part(base, "teleport"), 1);
    assert_eq!(part(base, "kill"), 1);
    // The largest kind first, then by name.
    assert_eq!(base.score.parts[1].name, "set_global");
    let dlc = row(&d, "dlc.esm", "shortcut");
    assert_eq!((dlc.score.value, dlc.score.of), (Some(1), Some(3)));
    let all = row(&d, ALL, "shortcut");
    assert_eq!((all.score.value, all.score.of), (Some(5), Some(9)));
    assert_eq!(part(all, "scenario files"), 2);
    assert!(d.notes[0].contains("fnv_played.json"), "{}", d.notes[0]);
}

const SIM_REPORT: &str = "# Simulation layer report\n\n## Summary\n\n\
- Programs (`.int`): 12 (3 critter, 9 map)\n- Build errors: 0\n\n\
## Sections (the lowering)\n\n\
| section | compiled | folded | dropped | fallback |\n|---|---:|---:|---:|---:|\n\
| dialogue | 70 | 500 | 25 | 5 |\n| scripts | 90 | 1 | 4 | 6 |\n\n\
### dialogue: reasons\n\n\
- 500 × INFO folded away for this speaker (first: A)\n\
- 20 × bark INFO not lowered (owner decision 14) (first: B)\n\
- 5 × INFO of a topic nothing leads to (first: C)\n\n\
## Sections (the build, `transpile::diag::summarize`)\n\n\
| section | compiled | folded | dropped | fallback | notes |\n|---|---|---:|---:|---:|---:|\n\
| dialogue | nodes 3 | 1 | 2 | 3 | 4 |\n\n\
### Dialogue: top reasons\n\n- 7 × barks and unreached INFOs\n";

#[test]
fn dimension_5_reads_the_lowering_table_of_the_sim_report() {
    let sim = sources::parse_sim_report(SIM_REPORT);
    assert_eq!(sim.programs, Some(12));
    assert_eq!(sim.build_errors, Some(0));
    assert_eq!(
        sim.sections.len(),
        2,
        "the build's table is not the lowering's"
    );
    assert_eq!(sim.reason("dialogue", "bark"), Some(20));
    assert_eq!(sim.reason("Dialogue", "bark"), None);
    let d = score::lowering(&sim);
    let all = row(&d, ALL, "every section");
    assert_eq!((all.score.value, all.score.of), (Some(160), Some(200)));
    assert_eq!(
        part(all, "bark lines not lowered (in dialogue's dropped)"),
        20
    );
    let dialogue = row(&d, ALL, "dialogue");
    assert_eq!(dialogue.score.percent, Some(70.0));
    assert_eq!(
        score::lowering(&sources::SimSummary::default()).status,
        Status::NotMeasured
    );
}

#[test]
fn dimension_6_gives_lines_per_speaker_and_source_infos_per_file() {
    let sim = sources::parse_sim_report(SIM_REPORT);
    let d = score::dialogue(&mir(), &sim);
    assert_eq!(d.status, Status::Partial);
    let lines = row(&d, ALL, "per speaker");
    assert_eq!((lines.score.value, lines.score.of), (Some(70), Some(100)));
    assert_eq!(part(lines, "bark lines not lowered"), 20);
    assert_eq!(part(lines, "lines of a topic nothing leads to"), 5);
    let base = row(&d, "base.esm", "source INFOs");
    assert_eq!((base.score.value, base.score.of), (None, Some(8)));
    assert_eq!(part(base, "combat"), 3);
    assert_eq!(row(&d, ALL, "source INFOs").score.of, Some(10));
}

#[test]
fn dimension_7_counts_voiced_lines_and_leaves_the_source_side_unmeasured() {
    let dir = tempfile::tempdir().unwrap();
    let dialog = dir.path().join("text").join("english").join("dialog");
    std::fs::create_dir_all(&dialog).unwrap();
    std::fs::write(
        dialog.join("md000001.msg"),
        "{100}{}{Hello.}\n{101}{fnv/abc_01}{Voiced.}\n# not a line\n{102}{ }{Blank sound.}\n",
    )
    .unwrap();
    std::fs::write(dialog.join("notes.txt"), "{1}{x}{not a msg}\n").unwrap();
    let (voiced, lines) = sources::voiced_lines(dir.path()).unwrap();
    assert_eq!((voiced, lines), (1, 3));
    let d = score::voice(&mir(), voiced, lines, None, &BTreeSet::new());
    assert_eq!(d.status, Status::NotMeasured);
    let layer = row(&d, ALL, "voices");
    assert_eq!((layer.score.value, layer.score.of), (Some(1), None));
    assert_eq!(row(&d, "dlc.esm", "response").score.of, Some(2));
}

#[test]
fn dimension_7_measures_voiced_responses_against_world_voice_index() {
    let dir = tempfile::tempdir().unwrap();
    let dialog = dir.path().join("text").join("english").join("dialog");
    let scripts = dir.path().join("scripts");
    std::fs::create_dir_all(&dialog).unwrap();
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        dialog.join("md000001.msg"),
        "{101}{FNV/v_aaaaaaaaaaaa}{Dialogue voiced.}\n{102}{}{Silent.}\n",
    )
    .unwrap();
    let asm = "\
.procedure start
.literal bark \"fnv/v_bbbbbbbbbbbb\"
.literal plain \"hello\"
.entry init
init:
    push.a start
    jmp
start:
    push.s bark
    pop
    push.s plain
    pop
    ret
";
    let image = emit::int::assemble(asm, &emit::int::Words::FALLOUT2).unwrap();
    std::fs::write(scripts.join("mo000001.int"), &image).unwrap();

    let (voiced, lines) = sources::voiced_lines(dir.path()).unwrap();
    assert_eq!((voiced, lines), (1, 2));
    let keys = sources::voiced_sound_keys(dir.path()).unwrap();
    assert_eq!(
        keys,
        BTreeSet::from([
            "fnv/v_aaaaaaaaaaaa".to_owned(),
            "fnv/v_bbbbbbbbbbbb".to_owned(),
        ])
    );

    let index = WorldVoiceIndex {
        schema_version: WORLD_VOICE_SCHEMA_VERSION,
        game_prefix: "fnv".to_owned(),
        plugins: BTreeMap::from([
            (
                "base.esm".to_owned(),
                WorldVoicePluginCounts {
                    total_responses: 9,
                    voiced_responses: 3,
                },
            ),
            (
                "dlc.esm".to_owned(),
                WorldVoicePluginCounts {
                    total_responses: 2,
                    voiced_responses: 1,
                },
            ),
        ]),
        actors_voice_types: BTreeMap::new(),
        responses: vec![
            // Played via default_sound in .msg
            WorldVoiceResponse {
                info: "base.esm:000001".to_owned(),
                response_index: 1,
                default_sound: "fnv/v_aaaaaaaaaaaa".to_owned(),
                by_voice_type: BTreeMap::from([(
                    "male01".to_owned(),
                    "fnv/v_aaaaaaaaaaaa".to_owned(),
                )]),
            },
            // Played via a non-default speaker voice type in scripts/*.int (mod_speak)
            WorldVoiceResponse {
                info: "base.esm:000002".to_owned(),
                response_index: 1,
                default_sound: "fnv/v_cccccccccccc".to_owned(),
                by_voice_type: BTreeMap::from([
                    ("male01".to_owned(), "fnv/v_cccccccccccc".to_owned()),
                    ("female01".to_owned(), "fnv/v_bbbbbbbbbbbb".to_owned()),
                ]),
            },
            // Voiced in source, not yet played by the layer
            WorldVoiceResponse {
                info: "base.esm:000003".to_owned(),
                response_index: 1,
                default_sound: "fnv/v_dddddddddddd".to_owned(),
                by_voice_type: BTreeMap::from([(
                    "male01".to_owned(),
                    "fnv/v_dddddddddddd".to_owned(),
                )]),
            },
            // DLC response, voiced in source, not yet played
            WorldVoiceResponse {
                info: "dlc.esm:000001".to_owned(),
                response_index: 1,
                default_sound: "fnv/v_eeeeeeeeeeee".to_owned(),
                by_voice_type: BTreeMap::from([(
                    "male01".to_owned(),
                    "fnv/v_eeeeeeeeeeee".to_owned(),
                )]),
            },
        ],
    };

    let d = score::voice(&mir(), voiced, lines, Some(&index), &keys);
    assert_eq!(d.status, Status::Measured);

    let base = row(&d, "base.esm", "voiced source");
    assert_eq!((base.score.value, base.score.of), (Some(2), Some(3)));
    assert_eq!(base.score.percent, Some(66.7));
    assert_eq!(part(base, "source response lines"), 9);
    assert_eq!(part(base, "without a voice file in the source"), 6);

    let dlc = row(&d, "dlc.esm", "voiced source");
    assert_eq!((dlc.score.value, dlc.score.of), (Some(0), Some(1)));
    assert_eq!(dlc.score.percent, Some(0.0));
    assert_eq!(part(dlc, "source response lines"), 2);
    assert_eq!(part(dlc, "without a voice file in the source"), 1);

    let all = row(&d, ALL, "voiced source");
    assert_eq!((all.score.value, all.score.of), (Some(2), Some(4)));
    assert_eq!(all.score.percent, Some(50.0));
    assert_eq!(part(all, "source response lines"), 11);
    assert_eq!(part(all, "without a voice file in the source"), 7);
    assert_eq!(part(all, "dialogue message lines voiced in the layer"), 1);
    assert_eq!(part(all, "dialogue message lines in the layer"), 2);
    assert_eq!(part(all, "voice sound keys in the layer"), 2);
}

fn hex(c: i32, r: i32) -> i32 {
    c + 200 * r
}

/// Opens the rectangle of columns `c` and rows `r` (inclusive).
fn open(e: &mut Elevation, c: (i32, i32), r: (i32, i32)) {
    for row in r.0..=r.1 {
        for col in c.0..=c.1 {
            e.blocked[hex(col, row) as usize] = false;
        }
    }
}

fn closed() -> Elevation {
    Elevation {
        blocked: vec![true; HEXES],
        exits: Vec::new(),
    }
}

fn grid(e: &mut Elevation, at: i32, to_map: i32, to_elevation: i32, to_hex: i32) {
    e.blocked[at as usize] = false;
    e.exits.push(Exit {
        hex: at,
        to_map,
        to_hex,
        to_elevation,
    });
}

#[test]
fn dimension_8_classifies_placements_by_the_walk_of_the_written_maps() {
    let mut e0 = closed();
    let mut e1 = closed();
    let mut e2 = closed();
    open(&mut e0, (40, 60), (40, 60)); // the entrance's room
    open(&mut e0, (100, 110), (40, 50)); // another map's door leads in
    open(&mut e0, (100, 110), (100, 110)); // an island with stairs out
    open(&mut e0, (150, 160), (40, 50)); // sealed
    open(&mut e1, (40, 60), (40, 60)); // up the stairs from the entrance
    open(&mut e1, (140, 160), (140, 160)); // up the island's stairs
    open(&mut e2, (40, 60), (40, 60)); // no stairs lead here
    grid(&mut e0, hex(61, 50), 1, 1, hex(50, 50));
    grid(&mut e0, hex(111, 105), 1, 1, hex(150, 150));
    let a = MapGrid {
        stem: "a".to_owned(),
        number: 1,
        entry_hex: hex(50, 50),
        entry_elevation: 0,
        elevations: [e0, e1, e2],
    };
    let mut b0 = closed();
    grid(&mut b0, hex(10, 10), 1, 0, hex(105, 45));
    let b = MapGrid {
        stem: "b".to_owned(),
        number: 2,
        entry_hex: hex(10, 11),
        entry_elevation: 0,
        elevations: [b0, closed(), closed()],
    };
    let place = |reference: &str, map: &str, at: Option<(usize, i32)>, hidden: bool| Placement {
        reference: reference.to_owned(),
        map: map.to_owned(),
        at,
        hidden,
    };
    let placements = vec![
        place("base.esm:000001", "a", Some((0, hex(45, 45))), false),
        // Beside the room, in the wall: its neighbour is free.
        place("base.esm:000002", "a", Some((0, hex(61, 45))), false),
        place("base.esm:000003", "a", Some((1, hex(55, 55))), false),
        // Hidden, in the reached room: reached (the map review's rule).
        place("base.esm:000004", "a", Some((0, hex(45, 45))), true),
        // Hidden, sealed away: hidden, not a fault of the walk.
        place("base.esm:00000d", "a", Some((0, hex(155, 45))), true),
        place("base.esm:000005", "a", None, false),
        place("base.esm:000006", "a", Some((0, hex(5, 5))), false),
        place("base.esm:000007", "a", Some((0, hex(105, 45))), false),
        place("base.esm:000008", "a", Some((2, hex(50, 50))), false),
        place("dlc.esm:000009", "a", Some((1, hex(150, 150))), false),
        place("dlc.esm:00000a", "a", Some((0, hex(105, 105))), false),
        place("dlc.esm:00000b", "a", Some((0, hex(155, 45))), false),
        place("dlc.esm:00000c", "zzz", Some((0, hex(1, 1))), false),
    ];
    let classes = reach::classify_all(&[a, b], &placements);
    assert_eq!(
        classes,
        vec![
            reach::REACHED,
            reach::REACHED,
            reach::REACHED,
            reach::REACHED,
            reach::HIDDEN,
            reach::NOT_PLACED,
            reach::NO_FREE_HEX,
            reach::OTHER_MAP,
            reach::UNLINKED_LEVEL,
            reach::STAIRS_FROM_ISLAND,
            reach::ISLAND_WITH_EXITS,
            reach::SEALED,
            reach::NO_MAP,
        ]
    );
    let classed: Vec<(String, &'static str)> = placements
        .iter()
        .map(|p| p.reference.clone())
        .zip(classes)
        .collect();
    let d = score::reachability(&mir().files, &classed, None);
    assert_eq!(d.status, Status::Measured);
    let base = row(&d, "base.esm", "reached");
    assert_eq!((base.score.value, base.score.of), (Some(4), Some(9)));
    assert_eq!(part(base, reach::HIDDEN), 1);
    assert_eq!(part(base, reach::UNLINKED_LEVEL), 1);
    let dlc = row(&d, "dlc.esm", "reached");
    assert_eq!((dlc.score.value, dlc.score.of), (Some(0), Some(4)));
    assert_eq!(part(dlc, reach::SEALED), 1);
    assert_eq!(row(&d, ALL, "reached").score.of, Some(13));
    let skipped = score::reachability(&mir().files, &[], Some("skipped".to_owned()));
    assert_eq!(skipped.status, Status::NotMeasured);
}

#[test]
fn the_gameplay_placements_are_the_level_assignment_lines_of_each_map() {
    let report = "# Map `maps/one.map` (map 1)\n\n## Levels\n\n\
        - level assignment: base.esm:000001 placed on level 1 (near-surface; z=1; MISC)\n\
        - level assignment: critter base.esm:000002 (z 5) moved from elevation 1 to elevation 0 (x)\n\
        # Map `maps/two.map` (map 2)\n\
        - level assignment: base.esm:000003 placed on level 0 (unlinked level 1, x; z=2; CONT)\n";
    assert_eq!(
        reach::level_assignments(report),
        vec![
            ("one".to_owned(), "base.esm:000001".to_owned()),
            ("two".to_owned(), "base.esm:000003".to_owned()),
        ]
    );
}

#[test]
fn dimension_9_counts_fights_against_kill_stand_ins() {
    let d = score::combat(
        &mir().files,
        "falloutnv",
        &scenarios(),
        &[run(true, &[], &[], &[])],
    );
    let base = row(&d, "base.esm", "fight");
    assert_eq!((base.score.value, base.score.of), (Some(1), Some(2)));
    assert_eq!(part(base, "kill"), 1);
    let all = row(&d, ALL, "fight");
    assert_eq!((all.score.value, all.score.of), (Some(2), Some(3)));
    assert!(d.notes.iter().any(|n| n.contains("won 1")), "{:?}", d.notes);
}

#[test]
fn dimension_10_is_not_measured_and_lists_the_check_bundles() {
    let world = tempfile::tempdir().unwrap();
    let write = |name: &str, ticks: u64, result: &str| {
        let dir = world.path().join("engine-check").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(r#"{{"format": "vault-autoplay-bundle", "ticks": {ticks}, "failure": null}}"#),
        )
        .unwrap();
        std::fs::write(
            dir.join("report.txt"),
            format!("result: {result}\nseed 1\n"),
        )
        .unwrap();
    };
    write("load-a", 30, "clean");
    write("autoplay", 2000, "stuck");
    std::fs::create_dir_all(world.path().join("engine-check").join("empty")).unwrap();
    let bundles = sources::engine_checks(world.path());
    assert_eq!(
        bundles,
        Bundles {
            runs: 2,
            ticks: 2030,
            not_clean: vec!["autoplay".to_owned()],
        }
    );
    let d = score::stability(&bundles);
    assert_eq!(d.status, Status::NotMeasured);
    assert_eq!(row(&d, ALL, "soak").score.value, None);
    assert!(d.notes[0].contains("autoplay"));
}

#[test]
fn dimension_11_measures_programs_and_their_largest_procedure() {
    let source = "\
.procedure start
.procedure big
.literal hi \"hi\"
.entry init
init:
    push.i 0
    pop
    push.a start
    jmp
start:
    push.i 1
    pop
    ret
big:
    push.i 1
    push.i 2
    add
    pop
    push.s hi
    pop
    ret
";
    let image = emit::int::assemble(source, &emit::int::Words::FALLOUT2).unwrap();
    let size = load::measure("t.int", &image).unwrap();
    assert_eq!(size.largest, ("big".to_owned(), 7));
    // The bootstrap's instructions, init's 4, start's 3 and big's 7.
    let bootstrap = size.instructions - 14;
    assert!((5..=21).contains(&bootstrap), "{bootstrap}");
    assert_eq!(size.budget(), load::BUDGET_MIN);
    assert_eq!(load::budget(20_000), 320_000);
    assert_eq!(load::budget(2_000_000), load::BUDGET_MAX);
    assert!(load::measure("bad.int", &image[..50]).is_err());
    let mut huge = size.clone();
    huge.file = "huge.int".to_owned();
    huge.instructions = 700_000;
    let d = score::load_budget(&[size, huge], Some(2));
    let all = row(&d, ALL, "half their budget");
    assert_eq!((all.score.value, all.score.of), (Some(1), Some(2)));
    assert!(
        all.score.parts[1].name.starts_with("huge.int"),
        "{:?}",
        all.score.parts
    );
}

#[test]
fn story_runs_are_read_from_stages_json_or_older_evidence() {
    let root = tempfile::tempdir().unwrap();
    // An older run: evidence.json and the build's story-index.json.
    let old = root.path().join("fnv_a").join("story").join("fnv_a");
    std::fs::create_dir_all(old.join("run")).unwrap();
    std::fs::write(
        root.path().join("fnv_a").join("story-index.json"),
        r#"{"game": "falloutnv", "globals": {
            "MF_QUEST_MAINONE_STAGE": {"index": 10, "initial": 0},
            "MF_QUEST_MAINONE_FLAGS": {"index": 11, "initial": 0},
            "MF_QUEST_MAINONE_DONE0": {"index": 12, "initial": 0},
            "MF_QUEST_MAINONE_OBJ5": {"index": 13, "initial": 0}},
          "quests": {"MAINONE": {"stage": 10, "flags": 11, "done": [12], "pend": [],
                                  "stages": [10, 20, 30]}}}"#,
    )
    .unwrap();
    std::fs::write(
        old.join("evidence.json"),
        r#"{"scenario": "a", "rows": [], "probes": 2, "evidence": {
            "probes": {"1": {"complete": true, "globals": {"10": 20, "12": 3, "40": 2}},
                       "2": {"complete": false, "globals": {"10": 30}}},
            "fights": {"7": {"result": "won", "ticks": 5, "rounds": 1, "player_hp": 9,
                             "killed": []}}}}"#,
    )
    .unwrap();
    // A newer run: stages.json beside its evidence.
    let new = root.path().join("fnv_b").join("story").join("fnv_b");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(new.join("evidence.json"), r#"{"scenario": "b"}"#).unwrap();
    let log = StageLog {
        schema: 1,
        scenario: "b".to_owned(),
        game: "falloutnv".to_owned(),
        played: true,
        ..StageLog::default()
    };
    std::fs::write(
        new.join("stages.json"),
        serde_json::to_string(&log).unwrap(),
    )
    .unwrap();
    let dirs = sources::find_evidence(root.path());
    assert_eq!(dirs, vec![old.clone(), new.clone()]);
    let scenarios = vec![
        sources::scenario_info(
            "fnv_a.json",
            r#"{"name": "a", "no_shortcuts": true, "steps": [{"do": "assert_zero_refusals"}]}"#,
        )
        .unwrap(),
    ];
    let endings = vec![WatchEnding {
        row: 1,
        global: 40,
        value: 2,
        art: "ends001".to_owned(),
        narration: "endn001".to_owned(),
    }];
    let a = sources::read_run(&old, &scenarios, &endings).unwrap();
    assert_eq!(a.source, "evidence.json");
    assert!(a.played, "by its scenario file");
    assert_eq!(a.log.reached.quests["MAINONE"], vec![10, 20]);
    assert_eq!(a.log.reached.endings.len(), 1);
    assert_eq!(a.fights, vec!["won"]);
    let b = sources::read_run(&new, &scenarios, &endings).unwrap();
    assert_eq!((b.source, b.played), ("stages.json", true));
    assert_eq!(b.log, log);
}

#[test]
fn content_files_come_from_form_keys() {
    assert_eq!(
        sources::file_of("FalloutNV.esm:0a1b2c").as_deref(),
        Some("falloutnv.esm")
    );
    assert_eq!(
        sources::file_of("deadmoney.esm:00ab12").as_deref(),
        Some("deadmoney.esm")
    );
    assert_eq!(sources::file_of("editor:Door"), None);
    assert_eq!(sources::file_of("x.esm:12"), None);
    assert_eq!(
        sources::files_named(r#"["Fallout3.esm:003f91", "Broken Steel.esm:00ab12", "x.esm:zz"]"#)
            .into_iter()
            .collect::<Vec<_>>(),
        ["broken steel.esm", "fallout3.esm"]
    );
    let toml = "[[content]]\nfile = \"base.esm\"\nmain_quests = [\"A\", \"B\"]\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.toml");
    std::fs::write(&path, toml).unwrap();
    let list = sources::read_main_quests(&path).unwrap();
    assert_eq!(list.content[0].main_quests, ["A", "B"]);
}

#[test]
fn a_world_s_quests_and_infos_are_read_from_its_mir() {
    let root = tempfile::tempdir().unwrap();
    let town = mir::fixture::mini_town(&root.path().join("source"));
    let out = root.path().join("mir");
    mir::extract(&town.options(&out, 1)).unwrap();
    let facts = sources::read_mir(&out).unwrap();
    assert_eq!(facts.game, "falloutnv");
    assert_eq!(facts.files.len(), 1);
    let main = facts
        .quests
        .iter()
        .find(|q| q.editor_id == "MTMainQuest")
        .unwrap();
    assert!(main.visible());
    assert_eq!(main.key(), "MTMAINQUEST");
    assert_eq!(
        main.stages.iter().map(|s| s.index).collect::<Vec<_>>(),
        [10, 20]
    );
    // No completing entry: the last stage.
    assert_eq!(main.completing(), (vec![20], false));
    let infos: u64 = facts.infos.values().flat_map(|k| k.values()).sum();
    assert!(infos >= 1);
}

#[test]
fn the_report_writes_markdown_and_json() {
    let mir = mir();
    let sim = sources::parse_sim_report(SIM_REPORT);
    let report = parity::Report {
        schema: parity::SCHEMA,
        world: "w".to_owned(),
        game: mir.game.clone(),
        content_files: mir.files.clone(),
        sources: vec!["synthetic".to_owned()],
        dimensions: vec![
            score::shortcuts(&mir.files, &mir.game, &scenarios()),
            score::lowering(&sim),
            score::stability(&Bundles::default()),
        ],
    };
    let md = parity::to_markdown(&report);
    assert!(md.starts_with("# Parity scoreboard: w\n"), "{md}");
    assert!(
        md.contains("| 4 | Shortcut burn-down | measured | 4 of 6 (66.7 %) | 1 of 3 (33.3 %) | 5 of 9 (55.6 %) |"),
        "{md}"
    );
    assert!(
        md.contains("| 10 | Stability | not measured yet | - | - | not measured yet |"),
        "{md}"
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["dimensions"][2]["status"], "not_measured");
    assert_eq!(json["dimensions"][0]["rows"][0]["score"]["value"], 4);
    assert_eq!(parity::thousands(1_234_567), "1,234,567");
    let _ = Path::new("");
}
