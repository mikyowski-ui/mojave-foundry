//! What a run left (contracts 13.6): the engine's stderr, read into the
//! state probes' values, the debug commands' outcomes, the refusals, the
//! world diagnostics and the maps loaded, and the evaluation of every step
//! against them. Separate from the engine launch, so that it is tested on
//! synthetic evidence.

use std::collections::BTreeMap;

use emit::probe::{ProbeLine, parse_line};
use serde::Serialize;

use super::plan::{Check, RunPlan};

/// The layer id the probe's log lines carry.
pub const PROBE_LAYER: &str = "story-probe";

/// One probe press's values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProbeRead {
    /// Map number, elevation, hex of the player.
    pub map: Option<(i32, i32, i32)>,
    pub globals: BTreeMap<u32, i32>,
    pub items: BTreeMap<u32, i32>,
    pub skills: BTreeMap<u32, i32>,
    /// Skill, before, after.
    pub sets: Vec<(u32, i32, i32)>,
    /// Its `end` line was read.
    pub complete: bool,
    /// The stderr line its `begin` stood on (from 0).
    pub line: usize,
}

/// Everything read from one engine run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Evidence {
    pub exit_code: Option<i32>,
    /// The engine printed "replay finished".
    pub finished: bool,
    /// The run was stopped for taking too long.
    pub timed_out: bool,
    pub probes: BTreeMap<u32, ProbeRead>,
    /// Each debug record's outcome, in order: refused, and the text.
    pub debug: Vec<(bool, String)>,
    /// Lines that say something was refused (not a debug command), with
    /// their stderr line.
    pub refusals: Vec<(usize, String)>,
    pub diagnostics: Vec<String>,
    /// Engine lines at error level.
    pub errors: Vec<String>,
    /// Maps loaded, in order.
    pub maps_loaded: Vec<String>,
    /// Other mod log lines (the layers' own).
    pub mod_log: Vec<String>,
}

fn field<'a>(record: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    record.get("fields")?.get(key)?.as_str()
}

/// Reads the engine's stderr (one JSON record per line; anything else is
/// kept as an error line when it mentions an error).
pub fn read(stderr: &str, exit_code: Option<i32>, timed_out: bool) -> Evidence {
    let mut e = Evidence {
        exit_code,
        timed_out,
        ..Evidence::default()
    };
    let prefix = format!("{PROBE_LAYER}: ");
    let mut current: Option<u32> = None;
    for (n, line) in stderr.lines().enumerate() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            if line.to_ascii_lowercase().contains("error") || line.contains("panicked") {
                e.errors.push(line.chars().take(400).collect());
            }
            continue;
        };
        let message = field(&record, "message").unwrap_or("");
        let level = record.get("level").and_then(|v| v.as_str()).unwrap_or("");
        if message == "replay finished" {
            e.finished = true;
        }
        if message == "debug command applied" || message == "debug command refused" {
            let refused = message.ends_with("refused");
            let text = format!(
                "{}{}",
                field(&record, "command").unwrap_or(""),
                field(&record, "error")
                    .map(|err| format!(": {err}"))
                    .unwrap_or_default()
            );
            e.debug.push((refused, text));
            continue;
        }
        if message == "world diagnostic" {
            e.diagnostics
                .push(field(&record, "error").unwrap_or("").to_owned());
            continue;
        }
        if message == "interactive map preview loaded" {
            e.maps_loaded
                .push(field(&record, "map").unwrap_or("").to_owned());
        }
        if let Some(text) = message.strip_prefix(&prefix) {
            match parse_line(text) {
                Some(ProbeLine::Begin(press)) => {
                    current = Some(press);
                    e.probes.insert(
                        press,
                        ProbeRead {
                            line: n,
                            ..ProbeRead::default()
                        },
                    );
                }
                Some(ProbeLine::End(press)) => {
                    if let Some(p) = e.probes.get_mut(&press) {
                        p.complete = true;
                    }
                    current = None;
                }
                Some(other) => {
                    let press = match &other {
                        ProbeLine::Set { press, .. }
                        | ProbeLine::Map { press, .. }
                        | ProbeLine::Global { press, .. }
                        | ProbeLine::Item { press, .. }
                        | ProbeLine::Skill { press, .. } => *press,
                        _ => continue,
                    };
                    if current != Some(press) {
                        continue;
                    }
                    let Some(p) = e.probes.get_mut(&press) else {
                        continue;
                    };
                    match other {
                        ProbeLine::Set {
                            skill,
                            before,
                            after,
                            ..
                        } => p.sets.push((skill, before, after)),
                        ProbeLine::Map {
                            map,
                            elevation,
                            hex,
                            ..
                        } => p.map = Some((map, elevation, hex)),
                        ProbeLine::Global { index, value, .. } => {
                            p.globals.insert(index, value);
                        }
                        ProbeLine::Item { pid, count, .. } => {
                            p.items.insert(pid, count);
                        }
                        ProbeLine::Skill { skill, value, .. } => {
                            p.skills.insert(skill, value);
                        }
                        _ => {}
                    }
                }
                None => {}
            }
            continue;
        }
        if record.get("target").and_then(|v| v.as_str()) == Some("vault_debug")
            && message.contains(": ")
            && !message.starts_with("tick ")
        {
            e.mod_log.push(message.chars().take(300).collect());
        }
        if message.to_ascii_lowercase().contains("refused") {
            e.refusals.push((
                n,
                format!(
                    "{message} {}",
                    record
                        .get("fields")
                        .map(|f| f.to_string())
                        .unwrap_or_default()
                )
                .chars()
                .take(400)
                .collect(),
            ));
        } else if level == "ERROR" {
            e.errors.push(
                format!(
                    "{message} {}",
                    record
                        .get("fields")
                        .map(|f| f.to_string())
                        .unwrap_or_default()
                )
                .chars()
                .take(400)
                .collect(),
            );
        }
    }
    e
}

/// A step's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    /// An action that was sent and that nothing reported refused.
    Done,
    Pass,
    Fail,
    /// An assertion the engine gives no way to check headless.
    Unsupported,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Self::Done => "DONE",
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Unsupported => "UNSUPPORTED",
        }
    }
    pub fn failed(self) -> bool {
        matches!(self, Self::Fail | Self::Unsupported)
    }
}

/// One row of the checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub step: String,
    pub kind: String,
    pub verdict: Verdict,
    pub detail: String,
}

/// The table rows of a run: one per step, then the run's own (the engine's
/// exit and finish).
pub fn evaluate(plan: &RunPlan, index: &super::index::StoryIndex, evidence: &Evidence) -> Vec<Row> {
    let mut rows = Vec::new();
    for step in &plan.steps {
        let (verdict, detail) = match &step.check {
            None => {
                let refused: Vec<String> = step
                    .debug
                    .iter()
                    .filter_map(|k| match evidence.debug.get(*k) {
                        Some((true, text)) => Some(format!("debug command refused: {text}")),
                        None => Some(format!("debug command {k} has no outcome in the log")),
                        Some((false, _)) => None,
                    })
                    .collect();
                if !refused.is_empty() {
                    (
                        Verdict::Fail,
                        format!("{}; {}", step.sent, refused.join("; ")),
                    )
                } else if let Some((skill, value)) = step.set {
                    match step
                        .probe
                        .and_then(|p| evidence.probes.get(&p))
                        .and_then(|p| p.sets.iter().find(|s| s.0 == skill))
                    {
                        Some(&(_, before, after)) if after >= value => {
                            (Verdict::Pass, format!("skill {skill}: {before} -> {after}"))
                        }
                        Some(&(_, before, after)) => (
                            Verdict::Fail,
                            format!("skill {skill}: {before} -> {after}, wanted at least {value}"),
                        ),
                        None => (
                            Verdict::Fail,
                            format!(
                                "skill {skill}: no probe output for probe {} (the key never \
                                 reached the probe)",
                                step.probe.unwrap_or(0)
                            ),
                        ),
                    }
                } else {
                    (Verdict::Done, step.sent.clone())
                }
            }
            Some(check) => check_row(check, step.probe, index, evidence),
        };
        rows.push(Row {
            step: step.label.clone(),
            kind: step.kind.to_owned(),
            verdict,
            detail,
        });
    }
    let engine_ok = evidence.exit_code == Some(0) && evidence.finished && !evidence.timed_out;
    rows.push(Row {
        step: "--".to_owned(),
        kind: "engine".to_owned(),
        verdict: if engine_ok {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        detail: format!(
            "exit {}, replay {}{}; {} script refusals, {} world diagnostics, {} engine errors, \
             maps loaded: {}",
            evidence
                .exit_code
                .map_or("none".to_owned(), |c| c.to_string()),
            if evidence.finished {
                "finished"
            } else {
                "NOT finished"
            },
            if evidence.timed_out {
                ", stopped (timeout)"
            } else {
                ""
            },
            evidence.refusals.len(),
            evidence.diagnostics.len(),
            evidence.errors.len(),
            if evidence.maps_loaded.is_empty() {
                "none".to_owned()
            } else {
                evidence.maps_loaded.join(" ")
            }
        ),
    });
    rows
}

fn check_row(
    check: &Check,
    probe: Option<u32>,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> (Verdict, String) {
    let press = probe.unwrap_or(0);
    let read = evidence.probes.get(&press).filter(|p| p.complete);
    let missing = || {
        (
            Verdict::Fail,
            format!(
                "no probe output for probe {press}: the engine did not run the probe there (the \
                 replay ended early, or a screen took the key)"
            ),
        )
    };
    match check {
        Check::Unresolved(why) => (Verdict::Fail, why.clone()),
        Check::Message { text } => (
            Verdict::Unsupported,
            format!(
                "\"{text}\": the engine writes no message-window line to any headless output \
                 (no log line, no state dump), so a message cannot be read back"
            ),
        ),
        Check::ZeroRefusals => {
            let limit = read.map_or(usize::MAX, |p| p.line);
            let found: Vec<&String> = evidence
                .refusals
                .iter()
                .filter(|(line, _)| *line < limit)
                .map(|(_, text)| text)
                .collect();
            if found.is_empty() {
                (Verdict::Pass, "0 refusals so far".to_owned())
            } else {
                (
                    Verdict::Fail,
                    format!("{} refusals so far, first: {}", found.len(), found[0]),
                )
            }
        }
        Check::QuestStage {
            quest,
            stage_global,
            stage,
            compare,
            done,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.globals.get(stage_global) else {
                return missing();
            };
            let mut ok = compare.holds(i64::from(got), i64::from(*stage));
            let mut detail = format!(
                "{quest} stage {got} (GVAR {stage_global}), wanted {} {stage}",
                compare.symbol()
            );
            if let Some((g, bit, want)) = done {
                let word = read.globals.get(g).copied().unwrap_or(0);
                let set = word & (1 << bit) != 0;
                ok &= set == *want;
                detail.push_str(&format!(
                    "; stage {stage} done bit {} (GVAR {g} = {word}, bit {bit}), wanted {}",
                    if set { "set" } else { "clear" },
                    if *want { "set" } else { "clear" }
                ));
            }
            (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
        }
        Check::Gvar {
            name,
            index: g,
            value,
            compare,
            mask,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.globals.get(g) else {
                return missing();
            };
            let (have, want) = match mask {
                Some(m) => (got & m, value & m),
                None => (got, *value),
            };
            let ok = compare.holds(i64::from(have), i64::from(want));
            (
                if ok { Verdict::Pass } else { Verdict::Fail },
                format!(
                    "{name} (GVAR {g}) = {got}{}, wanted {} {want}",
                    mask.map_or(String::new(), |m| format!(" (mask {m:#x}: {have})")),
                    compare.symbol()
                ),
            )
        }
        Check::Map { stem, number } => {
            let Some(read) = read else { return missing() };
            let Some((map, elevation, hex)) = read.map else {
                return missing();
            };
            let name = index
                .map_stem(map)
                .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
            (
                if i64::from(map) == i64::from(*number) {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "on {name} elevation {elevation} hex {hex}, wanted `{stem}` (map {number})"
                ),
            )
        }
        Check::Inventory { item, pid, count } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.items.get(pid) else {
                return missing();
            };
            (
                if i64::from(got) >= i64::from(*count) {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!("carries {got} of `{item}` (PID {pid}), wanted at least {count}"),
            )
        }
    }
}

/// The checklist as a fixed-width table.
pub fn table(name: &str, rows: &[Row]) -> String {
    let w_step = rows
        .iter()
        .map(|r| r.step.len())
        .max()
        .unwrap_or(4)
        .clamp(4, 40);
    let w_kind = rows.iter().map(|r| r.kind.len()).max().unwrap_or(4).max(4);
    let mut out = format!("scenario {name}\n");
    out.push_str(&format!(
        "{:<w_step$}  {:<w_kind$}  {:<11}  {}\n",
        "step", "kind", "result", "detail"
    ));
    for r in rows {
        let step: String = r.step.chars().take(w_step).collect();
        out.push_str(&format!(
            "{step:<w_step$}  {:<w_kind$}  {:<11}  {}\n",
            r.kind,
            r.verdict.word(),
            r.detail
        ));
    }
    let failed = rows.iter().filter(|r| r.verdict.failed()).count();
    let checks = rows.iter().filter(|r| r.verdict != Verdict::Done).count();
    out.push_str(&format!(
        "{}: {} of {checks} checks failed\n",
        if failed == 0 { "PASS" } else { "FAIL" },
        failed
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(message: &str) -> String {
        serde_json::json!({"level": "DEBUG", "fields": {"message": message}, "target": "vault_debug"})
            .to_string()
    }

    #[test]
    fn probe_lines_and_outcomes_are_read() {
        let text = [
            r#"{"level":"INFO","fields":{"message":"interactive map preview loaded","map":"maps/town.map","objects":3},"target":"x"}"#.to_owned(),
            r#"{"level":"INFO","fields":{"message":"debug command applied","command":"teleport"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"debug command refused","command":"spawn","error":"no such PID"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"x"},"target":"y"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"program refused: bad word"},"target":"y"}"#.to_owned(),
            line("story-probe: probe 1 begin"),
            line("story-probe: map 1 150 0 20100"),
            line("story-probe: g 1 700 20"),
            line("story-probe: p 1 41 2"),
            line("story-probe: set 1 12 45 100"),
            line("story-probe: probe 1 end"),
            line("mojave: hello"),
            r#"{"level":"INFO","fields":{"message":"replay finished"},"target":"z"}"#.to_owned(),
        ]
        .join("\n");
        let e = read(&text, Some(0), false);
        assert!(e.finished);
        assert_eq!(e.maps_loaded, vec!["maps/town.map"]);
        assert_eq!(e.debug.len(), 2);
        assert!(!e.debug[0].0 && e.debug[1].0);
        assert_eq!(e.refusals.len(), 1);
        assert_eq!(e.diagnostics.len(), 1);
        let p = &e.probes[&1];
        assert!(p.complete);
        assert_eq!(p.map, Some((150, 0, 20100)));
        assert_eq!(p.globals[&700], 20);
        assert_eq!(p.items[&41], 2);
        assert_eq!(p.sets, vec![(12, 45, 100)]);
        assert_eq!(e.mod_log, vec!["mojave: hello"]);
    }

    use super::super::index::{IndexMap, StoryIndex};
    use super::super::plan::StepPlan;
    use super::super::scenario::Compare;

    fn step(n: usize, check: Option<Check>) -> StepPlan {
        StepPlan {
            number: n,
            label: format!("{n:>2} s"),
            kind: "assert",
            sent: "sent".to_owned(),
            debug: Vec::new(),
            probe: Some(1),
            check,
            set: None,
        }
    }

    fn plan(steps: Vec<StepPlan>) -> RunPlan {
        RunPlan {
            lines: Vec::new(),
            probe: emit::probe::ProbeSpec::default(),
            start_map: "town".to_owned(),
            steps,
            probes: 1,
            debug_records: 0,
            elapsed_ms: 0,
        }
    }

    /// Probe 1: on map 150 hex 20100, GVAR 700 = 30, GVAR 701 = 0b1010,
    /// two of PID 41; one refusal after the probe.
    fn evidence() -> Evidence {
        let mut probes = BTreeMap::new();
        probes.insert(
            1,
            ProbeRead {
                map: Some((150, 0, 20100)),
                globals: [(700, 30), (701, 0b1010)].into_iter().collect(),
                items: [(41, 2)].into_iter().collect(),
                skills: BTreeMap::new(),
                sets: vec![(12, 20, 60)],
                complete: true,
                line: 10,
            },
        );
        Evidence {
            exit_code: Some(0),
            finished: true,
            probes,
            refusals: vec![(20, "program refused".to_owned())],
            ..Evidence::default()
        }
    }

    fn index() -> StoryIndex {
        StoryIndex {
            maps: vec![IndexMap {
                stem: "town".to_owned(),
                number: 150,
                file: "maps/town.map".to_owned(),
            }],
            ..StoryIndex::default()
        }
    }

    fn verdicts(checks: Vec<Check>, e: &Evidence) -> Vec<Verdict> {
        let steps = checks
            .into_iter()
            .enumerate()
            .map(|(k, c)| step(k + 1, Some(c)))
            .collect();
        let rows = evaluate(&plan(steps), &index(), e);
        rows.iter().map(|r| r.verdict).collect()
    }

    #[test]
    fn every_assertion_passes_and_fails_as_its_evidence_says() {
        let e = evidence();
        let stage = |stage, compare, done| Check::QuestStage {
            quest: "Q".to_owned(),
            stage_global: 700,
            stage,
            compare,
            done,
        };
        let gvar = |value, compare, mask| Check::Gvar {
            name: "G".to_owned(),
            index: 701,
            value,
            compare,
            mask,
        };
        let map = |stem: &str, number| Check::Map {
            stem: stem.to_owned(),
            number,
        };
        let items = |count| Check::Inventory {
            item: "a.esm:000009".to_owned(),
            pid: 41,
            count,
        };
        let pass = vec![
            stage(30, Compare::Eq, None),
            stage(20, Compare::Ge, Some((701, 1, true))),
            stage(40, Compare::Lt, Some((701, 2, false))),
            gvar(0b1010, Compare::Eq, None),
            gvar(0b0010, Compare::Eq, Some(0b0011)),
            map("town", 150),
            items(2),
            Check::ZeroRefusals,
        ];
        let got = verdicts(pass, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Pass),
            "{got:?}"
        );
        assert_eq!(got.last(), Some(&Verdict::Pass), "the engine row");
        let fail = vec![
            stage(40, Compare::Eq, None),
            stage(30, Compare::Eq, Some((701, 0, true))),
            gvar(5, Compare::Eq, None),
            gvar(0, Compare::Eq, Some(0b1000)),
            map("bar", 151),
            items(3),
            Check::Unresolved("no such quest".to_owned()),
        ];
        let got = verdicts(fail, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Fail),
            "{got:?}"
        );
        // A message cannot be read back: unsupported, which fails the run.
        let got = verdicts(
            vec![Check::Message {
                text: "x".to_owned(),
            }],
            &e,
        );
        assert_eq!(got[0], Verdict::Unsupported);
        assert!(got[0].failed());
        // Refusals before the probe fail it; a missing probe fails all.
        let mut early = evidence();
        early.refusals = vec![(3, "refused".to_owned())];
        assert_eq!(
            verdicts(vec![Check::ZeroRefusals], &early)[0],
            Verdict::Fail
        );
        let mut none = evidence();
        none.probes.clear();
        assert_eq!(verdicts(vec![map("town", 150)], &none)[0], Verdict::Fail);
        // An engine that did not finish fails its own row.
        let mut short = evidence();
        short.finished = false;
        let rows = evaluate(&plan(Vec::new()), &index(), &short);
        assert_eq!(rows[0].verdict, Verdict::Fail);
    }

    #[test]
    fn actions_fail_on_refused_debug_commands_and_skills_short_of_their_value() {
        let mut e = evidence();
        e.debug = vec![
            (false, "teleport".to_owned()),
            (true, "spawn: no PID".to_owned()),
        ];
        let mut ok = step(1, None);
        ok.debug = vec![0];
        let mut refused = step(2, None);
        refused.debug = vec![1];
        let mut raised = step(3, None);
        raised.set = Some((12, 60));
        let mut short = step(4, None);
        short.set = Some((12, 80));
        let rows = evaluate(&plan(vec![ok, refused, raised, short]), &index(), &e);
        let got: Vec<Verdict> = rows.iter().map(|r| r.verdict).collect();
        assert_eq!(
            got,
            vec![
                Verdict::Done,
                Verdict::Fail,
                Verdict::Pass,
                Verdict::Fail,
                Verdict::Pass
            ]
        );
        let text = table("t", &rows);
        assert!(text.contains("FAIL: 2 of 4 checks failed"), "{text}");
    }
}
