//! `mojave-convert test-story` end to end on a synthetic build, with a
//! stand-in for the engine (a script that prints the stderr a run with the
//! state probe prints): the checklist, the evidence files, and the exit
//! status (zero when every check passes, non-zero when one fails or the
//! scenario does not parse). No game install, no engine.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A build directory: one map `town` (number 150) with a terminal placed
/// at hex 20100, its walkable hexes, an item, and the globals of a quest
/// `Q1`.
fn build(dir: &Path) {
    let layer = dir.join("mods").join("mojave");
    std::fs::create_dir_all(layer.join("data")).unwrap();
    std::fs::write(
        layer.join("vault-mod.toml"),
        "name = \"t\"\nid = \"mojave\"\napi = 1\nversion = \"0.1.0\"\n\n[[maps]]\nfile = \
         \"maps/town.map\"\nnumber = 150\n",
    )
    .unwrap();
    std::fs::write(
        layer.join("data").join("vault13.gam"),
        "GAME_GLOBAL_VARS:\nGVAR_A :=0;\nMF_QUEST_Q1_STAGE = 0;\nMF_QUEST_Q1_DONE0 = 0;\n",
    )
    .unwrap();
    std::fs::write(
        layer.join("data").join("city.txt"),
        "[Area 00]\narea_name=Far\nstart_state=Off\nentrance_0=On,1,2,Far Gate,-1,-1,0\n\
         [Area 49]\narea_name=Town\nstart_state=On\nentrance_0=On,1,2,Town Square,0,20100,0\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("map-placements.json"),
        r#"{"schema_version": 2, "origin": "stage", "layer": "t", "game": "fallout3",
            "maps": [{"stem": "town", "file": "maps/town.map", "number": 150}],
            "placed": [{"map": "town", "map_number": 150, "elevation": 0, "hex": 20100,
                        "object_id": 7, "pid": 33554433, "kind": "terminal", "critter": false,
                        "reference": "test.esm:000001"},
                       {"map": "town", "map_number": 150, "elevation": 0, "hex": 20104,
                        "object_id": 8, "pid": 16777217, "kind": "critter", "critter": true,
                        "reference": "test.esm:000002", "hidden": true}],
            "unplaced": []}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("map-sim.json"),
        r#"{"schema_version": 1, "maps": [{"stem": "town",
            "walkable": [{"elevation": 0, "count": 3, "runs": "20099-20101"}]}],
            "items": {"test.esm:000009": 41}}"#,
    )
    .unwrap();
}

/// A stand-in engine printing `probes` (each a list of value lines, `N`
/// standing for the press), then the replay's end.
fn engine_printing(dir: &Path, name: &str, probes: &[&[&str]]) -> PathBuf {
    let mut messages = vec!["interactive map preview loaded".to_owned()];
    for (k, lines) in probes.iter().enumerate() {
        let n = (k + 1).to_string();
        messages.push(format!("story-probe: probe {n} begin"));
        messages.extend(
            lines
                .iter()
                .map(|l| format!("story-probe: {}", l.replace('N', &n))),
        );
        messages.push(format!("story-probe: probe {n} end"));
    }
    messages.push("replay finished".to_owned());
    let mut script = String::from("#!/bin/sh\n");
    for m in messages {
        script.push_str(&format!(
            "printf '%s\\n' '{{\"level\":\"DEBUG\",\"fields\":{{\"message\":\"{m}\"}},\"target\":\"vault_debug\"}}' >&2\n"
        ));
    }
    script.push_str("exit 0\n");
    let path = dir.join(name);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// A stand-in engine printing two probes: the stage global (index 1) at
/// 20, two of PID 41, the player on map 150.
fn engine(dir: &Path) -> PathBuf {
    let probe = |n: u32, rest: &[&str]| {
        let mut lines = vec![format!("story-probe: probe {n} begin")];
        lines.extend(
            rest.iter()
                .map(|l| format!("story-probe: {}", l.replace("N", &n.to_string()))),
        );
        lines.push(format!("story-probe: probe {n} end"));
        lines
    };
    let mut messages = vec!["interactive map preview loaded".to_owned()];
    for n in [1, 2, 3] {
        messages.extend(probe(
            n,
            &["map N 150 0 20100", "g N 1 20", "g N 2 3", "p N 41 2"],
        ));
    }
    messages.push("debug command applied".to_owned());
    messages.push("replay finished".to_owned());
    let mut script = String::from("#!/bin/sh\n");
    for m in messages {
        script.push_str(&format!(
            "printf '%s\\n' '{{\"level\":\"DEBUG\",\"fields\":{{\"message\":\"{m}\"}},\"target\":\"vault_debug\"}}' >&2\n"
        ));
    }
    script.push_str("exit 0\n");
    let path = dir.join("engine.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn run(dir: &Path, scenario: &str) -> (bool, String) {
    let stand_in = engine(dir);
    run_with(dir, scenario, &stand_in)
}

fn run_with(dir: &Path, scenario: &str, stand_in: &Path) -> (bool, String) {
    let file = dir.join("story.json");
    std::fs::write(&file, scenario).unwrap();
    let fo3 = dir.join("fo3");
    std::fs::create_dir_all(fo3.join("Data")).unwrap();
    let f2 = dir.join("fallout2");
    std::fs::create_dir_all(&f2).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mojave-convert"))
        .arg("test-story")
        .arg("--layer")
        .arg(dir.join("unused.layer.toml"))
        .arg("--scenario")
        .arg(&file)
        .arg("--engine")
        .arg(stand_in)
        .arg("--fo3")
        .arg(&fo3)
        .arg("--f2")
        .arg(&f2)
        .arg("--out")
        .arg(dir.join("out"))
        .arg("--built")
        .arg(dir.join("build"))
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn passing_and_failing_scenarios_set_the_exit_status() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    build(&dir.join("build"));
    let (ok, text) = run(
        dir,
        r#"{"name": "pass", "game": "fo3", "steps": [
            {"do": "teleport", "near": "test.esm:000001"},
            {"do": "use", "target": "test.esm:000001"},
            {"do": "assert_map", "map": "town"},
            {"do": "assert_quest_stage", "quest": "Q1", "stage": 20},
            {"do": "assert_gvar", "global": "MF_QUEST_Q1_DONE0", "value": 1, "mask": 1},
            {"do": "assert_inventory_has", "item": "test.esm:000009", "count": 2},
            {"do": "assert_zero_refusals"}
        ]}"#,
    );
    assert!(ok, "{text}");
    assert!(text.contains("PASS: 0 of"), "{text}");
    let evidence = dir.join("out").join("story").join("pass");
    for file in [
        "table.txt",
        "evidence.json",
        "input.jsonl",
        "probe.asm",
        "story-report.md",
    ] {
        assert!(evidence.join(file).is_file(), "{file}");
    }
    assert!(dir.join("out").join("story-index.json").is_file());
    let log = std::fs::read_to_string(evidence.join("input.jsonl")).unwrap();
    assert!(log.contains("\"op\":\"interact\""), "{log}");
    // The build was only read.
    assert!(!dir.join("build").join("load_order.toml").exists());

    let (ok, text) = run(
        dir,
        r#"{"name": "fail", "steps": [
            {"do": "assert_quest_stage", "quest": "Q1", "stage": 30},
            {"do": "assert_message_contains", "text": "hello"}
        ]}"#,
    );
    assert!(!ok, "{text}");
    assert!(text.contains("FAIL"), "{text}");
    assert!(text.contains("UNSUPPORTED"), "{text}");

    let (ok, text) = run(dir, r#"{"name": "bad", "steps": [{"do": "fly"}]}"#);
    assert!(!ok);
    assert!(text.contains("`do` is `fly`"), "{text}");
}

#[test]
fn visibility_and_area_assertions_read_the_probe_end_to_end() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    build(&dir.join("build"));
    let scenario = r#"{"name": "seen", "steps": [
        {"do": "assert_visible", "target": "test.esm:000002"},
        {"do": "assert_area_known", "area": "Town", "known": true},
        {"do": "assert_area_known", "area": 0, "known": false}
    ]}"#;
    // The copy written hidden has shown itself: PASS.
    let shown = engine_printing(
        dir,
        "shown.sh",
        &[
            &[
                "map N 150 0 20100",
                "a N 0 0",
                "a N 49 1",
                "o N 8 1 16777217 16 0 20104",
            ],
            &["map N 150 0 20100", "a N 0 0", "a N 49 1"],
        ],
    );
    let (ok, text) = run_with(dir, scenario, &shown);
    assert!(ok, "{text}");
    assert!(text.contains("shown"), "{text}");
    let evidence = dir.join("out").join("story").join("seen");
    let probe = std::fs::read_to_string(evidence.join("probe.asm")).unwrap();
    // The probe looks the object up with sfall's list words.
    assert!(
        probe.contains("op 0x820d") && probe.contains("push.i 8"),
        "{probe}"
    );
    let index = std::fs::read_to_string(dir.join("out").join("story-index.json")).unwrap();
    assert!(index.contains("\"areas\""), "{index}");
    // Still hidden (flag 0x01): FAIL, and the run exits non-zero.
    let hidden = engine_printing(
        dir,
        "hidden.sh",
        &[
            &[
                "map N 150 0 20100",
                "a N 0 1",
                "a N 49 1",
                "o N 8 1 16777217 17 0 20104",
            ],
            &["map N 150 0 20100"],
        ],
    );
    let (ok, text) = run_with(dir, scenario, &hidden);
    assert!(!ok, "{text}");
    assert!(text.contains("HIDDEN"), "{text}");
    assert!(text.contains("FAIL: 2 of"), "{text}");
    // A travel has no way off a map without exit grids: the plan says so.
    let (ok, text) = run_with(
        dir,
        r#"{"name": "go", "steps": [{"do": "travel_area", "area": 49}]}"#,
        &hidden,
    );
    assert!(!ok);
    assert!(text.contains("no exit grid of `town`"), "{text}");
    let (ok, text) = run_with(
        dir,
        r#"{"name": "go", "steps": [{"do": "travel_area", "area": 12}]}"#,
        &hidden,
    );
    assert!(!ok);
    assert!(text.contains("area 12 is not on the world map"), "{text}");
}
