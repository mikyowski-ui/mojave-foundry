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
        dir.join("map-placements.json"),
        r#"{"schema_version": 2, "origin": "stage", "layer": "t", "game": "fallout3",
            "maps": [{"stem": "town", "file": "maps/town.map", "number": 150}],
            "placed": [{"map": "town", "map_number": 150, "elevation": 0, "hex": 20100,
                        "object_id": 7, "pid": 33554433, "kind": "terminal", "critter": false,
                        "reference": "test.esm:000001"}],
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
        .arg(engine(dir))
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
