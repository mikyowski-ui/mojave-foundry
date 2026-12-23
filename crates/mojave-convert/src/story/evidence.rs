//! What a run left (contracts 13.6): the engine's stderr, read into the
//! state probes' values, the debug commands' outcomes, the refusals, the
//! world diagnostics and the maps loaded, and the evaluation of every step
//! against them. Separate from the engine launch, so that it is tested on
//! synthetic evidence.

use std::collections::BTreeMap;

use emit::probe::{FLAG_HIDDEN, NO_SLOT, ProbeLine, parse_line};
use serde::{Deserialize, Serialize};

use super::plan::{Check, RunPlan};
use super::scenario::FIGHT_ALIVE;

/// The layer id the probe's log lines carry.
pub const PROBE_LAYER: &str = "story-probe";

/// One probe press's values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeRead {
    /// Map number, elevation, hex of the player.
    pub map: Option<(i32, i32, i32)>,
    pub globals: BTreeMap<u32, i32>,
    pub items: BTreeMap<u32, i32>,
    pub skills: BTreeMap<u32, i32>,
    /// Skill, before, after.
    pub sets: Vec<(u32, i32, i32)>,
    /// Area number to its known state (0 or 1).
    pub areas: BTreeMap<u32, i32>,
    /// The current map's area.
    pub area: Option<i32>,
    /// Map object id to what the press found.
    pub objects: BTreeMap<u32, ObjectRead>,
    /// Item PID to its slot (`NO_SLOT`: neither worn nor held).
    pub equipped: BTreeMap<u32, i32>,
    /// Items put on (`on`) or taken off: PID, on, slot before, slot after.
    pub equips: Vec<(u32, bool, i32, i32)>,
    /// Objects killed: map object id, whether a placed object held it.
    pub kills: Vec<(u32, bool)>,
    /// Its `end` line was read.
    pub complete: bool,
    /// The stderr line its `begin` stood on (from 0).
    pub line: usize,
}

/// A placed object as a probe found it (`found` false: no placed object
/// of the world holds the id).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRead {
    pub found: bool,
    pub pid: i32,
    pub flags: i32,
    pub elevation: i32,
    pub hex: i32,
}

/// Everything read from one engine run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
    /// The engine's `fights` rows, by the fight record's `command_id`.
    pub fights: BTreeMap<u64, Fight>,
}

/// One `fights` row of the replay's summary line (engine `3b6bc25`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fight {
    pub result: String,
    pub ticks: u64,
    pub rounds: u64,
    pub player_hp: i64,
    pub killed: Vec<u64>,
}

/// Reads the `fights` rows from the engine's stdout (the replay's JSON
/// summary line; a log without a fight prints none).
pub fn fights(stdout: &str) -> BTreeMap<u64, Fight> {
    let mut out = BTreeMap::new();
    for line in stdout.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(rows) = record.get("fights").and_then(|v| v.as_array()) else {
            continue;
        };
        for row in rows {
            let Some(id) = row.get("command_id").and_then(|v| v.as_u64()) else {
                continue;
            };
            let number = |k: &str| row.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
            out.insert(
                id,
                Fight {
                    result: row
                        .get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned(),
                    ticks: number("ticks"),
                    rounds: number("rounds"),
                    player_hp: row.get("player_hp").and_then(|v| v.as_i64()).unwrap_or(0),
                    killed: row
                        .get("killed")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
                        .unwrap_or_default(),
                },
            );
        }
    }
    out
}

/// A fight step's row: the result wanted (or alive: `won` or `ended`). With
/// `end_combat`, a standstill (`timeout`) passes too: the player ends it.
fn fight_row(
    id: u64,
    expect: Option<&str>,
    end_combat: bool,
    evidence: &Evidence,
) -> (Verdict, String) {
    let Some(f) = evidence.fights.get(&id) else {
        return (
            Verdict::Fail,
            format!("no `fights` row for record {id} (the replay did not reach it)"),
        );
    };
    // A player killed before the step reads `no_combat`: nobody alive.
    let dead = f.player_hp <= 0 && expect != Some("died");
    let standstill = end_combat && f.result == "timeout" && !dead;
    let ok = standstill
        || match expect {
            _ if dead => false,
            Some(FIGHT_ALIVE) => matches!(f.result.as_str(), "won" | "ended" | "no_combat"),
            Some(want) => f.result == want,
            None => matches!(f.result.as_str(), "won" | "ended"),
        };
    let want = expect.map_or("won or ended (alive)".to_owned(), str::to_owned);
    let detail = format!(
        "{}: {} rounds, {} ticks, player HP {}, {} killed{}",
        f.result,
        f.rounds,
        f.ticks,
        f.player_hp,
        f.killed.len(),
        if standstill {
            "; the player asks to end combat".to_owned()
        } else if ok {
            String::new()
        } else {
            format!("; wanted {want}")
        }
    );
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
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
            let error = field(&record, "error").unwrap_or("");
            // A layer's script the engine refused at load (its stack model
            // or word set): the whole program never runs, so it is a
            // refusal as well as a diagnostic.
            if error.contains("refused at load") {
                e.refusals.push((n, error.chars().take(400).collect()));
            }
            e.diagnostics.push(error.to_owned());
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
                    let Some(press) = other.press() else {
                        continue;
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
                        ProbeLine::Area { area, known, .. } => {
                            p.areas.insert(area, known);
                        }
                        ProbeLine::CurrentArea { area, .. } => p.area = Some(area),
                        ProbeLine::Equip {
                            pid,
                            on,
                            before,
                            after,
                            ..
                        } => p.equips.push((pid, on, before, after)),
                        ProbeLine::Equipped { pid, slot, .. } => {
                            p.equipped.insert(pid, slot);
                        }
                        ProbeLine::Kill { id, found, .. } => p.kills.push((id, found)),
                        ProbeLine::Object {
                            id,
                            found,
                            pid,
                            flags,
                            elevation,
                            hex,
                            ..
                        } => {
                            p.objects.insert(
                                id,
                                ObjectRead {
                                    found,
                                    pid,
                                    flags,
                                    elevation,
                                    hex,
                                },
                            );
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
        let refused: Vec<String> = step
            .debug
            .iter()
            .filter_map(|k| match evidence.debug.get(*k) {
                Some((true, text)) => Some(format!("debug command refused: {text}")),
                None => Some(format!("debug command {k} has no outcome in the log")),
                Some((false, _)) => None,
            })
            .collect();
        let (verdict, detail) = match &step.check {
            Some(_) if !refused.is_empty() => (
                Verdict::Fail,
                format!("{}; {}", step.sent, refused.join("; ")),
            ),
            None => {
                if !refused.is_empty() {
                    (
                        Verdict::Fail,
                        format!("{}; {}", step.sent, refused.join("; ")),
                    )
                } else if let Some((id, expect, end_combat)) = &step.fight {
                    fight_row(*id, expect.as_deref(), *end_combat, evidence)
                } else if let Some((pid, on)) = step.equip {
                    equip_row(pid, on, step, evidence)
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

/// Where an item is, in words.
fn slot_words(slot: i32) -> String {
    match slot {
        0 => "worn (slot 0)".to_owned(),
        1 | 2 => format!("held (slot {slot})"),
        NO_SLOT => "neither worn nor held".to_owned(),
        other => format!("in slot {other}"),
    }
}

/// An item put on or taken off: its slot after the press says.
fn equip_row(
    pid: u32,
    on: bool,
    step: &super::plan::StepPlan,
    evidence: &Evidence,
) -> (Verdict, String) {
    let press = step.probe.unwrap_or(0);
    let read = evidence.probes.get(&press);
    let Some(&(_, _, before, after)) =
        read.and_then(|p| p.equips.iter().find(|e| e.0 == pid && e.1 == on))
    else {
        return (
            Verdict::Fail,
            format!(
                "{}; no probe output for probe {press} (the key never reached the probe)",
                step.sent
            ),
        );
    };
    let carried = read.and_then(|p| p.items.get(&pid).copied()).unwrap_or(0);
    let ok = if on {
        after != NO_SLOT
    } else {
        after == NO_SLOT
    };
    let mut detail = format!(
        "{}: {} -> {}, carries {carried}",
        step.sent,
        slot_words(before),
        slot_words(after)
    );
    if !ok {
        detail.push_str(if on && carried == 0 {
            "; the player carries none (give_item first)"
        } else if on {
            "; the engine did not put it on"
        } else {
            "; the engine did not take it off"
        });
    }
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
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
        Check::AreaKnown { area, name, known } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.areas.get(area) else {
                return missing();
            };
            let is = got != 0;
            (
                if is == *known {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "area {area} \"{name}\" is {} on the world map (metarule 17 = {got}), wanted \
                     {}",
                    if is { "known" } else { "not known" },
                    if *known { "known" } else { "not known" }
                ),
            )
        }
        Check::Travel {
            area,
            name,
            entrance,
            before,
            after,
        } => travel_row(
            *area,
            name,
            entrance.as_ref(),
            *before,
            *after,
            index,
            evidence,
        ),
        Check::Visible { target, candidates } => {
            let Some(read) = read else { return missing() };
            let Some((map, elevation, hex)) = read.map else {
                return missing();
            };
            visible_row(target, candidates, (map, elevation, hex), read, index)
        }
        Check::Killed { target, candidates } => {
            let Some(read) = read else { return missing() };
            let killed: Vec<String> = candidates
                .iter()
                .filter(|c| {
                    c.id.as_ref()
                        .is_ok_and(|id| read.kills.iter().any(|k| k.0 == *id && k.1))
                })
                .map(|c| format!("`{}` (object {})", c.reference, c.id.clone().unwrap_or(0)))
                .collect();
            if killed.is_empty() {
                (
                    Verdict::Fail,
                    format!(
                        "no placed entry of `{target}` was found on the player's map to kill \
                         (kill lines: {:?})",
                        read.kills
                    ),
                )
            } else {
                (
                    Verdict::Pass,
                    format!("PRECONDITION: killed {}", killed.join(", ")),
                )
            }
        }
        Check::Equipped {
            item,
            pid,
            equipped,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&slot) = read.equipped.get(pid) else {
                return missing();
            };
            let carried = read.items.get(pid).copied().unwrap_or(0);
            let is = slot != NO_SLOT;
            (
                if is == *equipped {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "`{item}` (PID {pid}) {}, carries {carried}; wanted {}",
                    slot_words(slot),
                    if *equipped {
                        "worn or held"
                    } else {
                        "neither worn nor held"
                    }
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

/// `assert_visible`: the target's entries on the player's map (by the
/// probe's map number), each looked up by its id. Visible: found with its
/// PID, on the player's elevation, the hidden flag clear.
fn visible_row(
    target: &str,
    candidates: &[super::plan::Candidate],
    (map, elevation, hex): (i32, i32, i32),
    read: &ProbeRead,
    index: &super::index::StoryIndex,
) -> (Verdict, String) {
    let map_name = index
        .map_stem(map)
        .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
    let here: Vec<&super::plan::Candidate> = candidates
        .iter()
        .filter(|c| i64::from(c.map_number) == i64::from(map))
        .collect();
    if here.is_empty() {
        let elsewhere: BTreeMap<&str, usize> =
            candidates.iter().fold(BTreeMap::new(), |mut m, c| {
                *m.entry(c.map.as_str()).or_default() += 1;
                m
            });
        return (
            Verdict::Fail,
            format!(
                "`{target}` has no placed entry on the player's map {map_name}: its entries are on {}",
                elsewhere
                    .iter()
                    .map(|(m, n)| format!("`{m}` ({n})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let mut visible = false;
    let mut words = Vec::new();
    for c in &here {
        let what = if c.presence {
            format!("presence copy `{}`", c.reference)
        } else {
            format!("`{}`", c.reference)
        };
        let id = match &c.id {
            Ok(id) => *id,
            Err(why) => {
                words.push(format!("{what}: {why}"));
                continue;
            }
        };
        let Some(o) = read.objects.get(&id) else {
            words.push(format!("{what} (object {id}): no probe output"));
            continue;
        };
        if !o.found {
            words.push(format!(
                "{what} (object {id}): no placed object of the world holds the id (removed, \
                 picked up or renumbered)"
            ));
            continue;
        }
        if c.pid.is_some_and(|p| i64::from(p) != i64::from(o.pid)) {
            words.push(format!(
                "{what} (object {id}): the object holding the id has PID {:#x}, not {:#x}: \
                 another object",
                o.pid,
                c.pid.unwrap_or(0)
            ));
            continue;
        }
        let hidden = o.flags & FLAG_HIDDEN != 0;
        let level = o.elevation == elevation;
        let state = match (hidden, level) {
            (false, true) => {
                visible = true;
                "shown"
            }
            (true, _) => "HIDDEN (its hidden flag is set: neither drawn nor clickable)",
            (false, false) => "shown, but on another elevation than the player",
        };
        words.push(format!(
            "{what} (object {id}) at hex {} elevation {}: {state}",
            o.hex, o.elevation
        ));
    }
    (
        if visible {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        format!(
            "player on {map_name} elevation {elevation} hex {hex}; {}",
            words.join("; ")
        ),
    )
}

/// `travel_area`: the area known before (the world map refuses an unknown
/// one), then the player on a map of the area (its entrance's map when the
/// build has it).
fn travel_row(
    area: u32,
    name: &str,
    entrance: Option<&super::plan::TravelEntrance>,
    before: u32,
    after: u32,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> (Verdict, String) {
    let complete = |press: u32| evidence.probes.get(&press).filter(|p| p.complete);
    let (Some(first), Some(last)) = (complete(before), complete(after)) else {
        return (
            Verdict::Fail,
            format!(
                "no probe output for probes {before} and {after}: the engine did not run the \
                 probe there (the replay ended early)"
            ),
        );
    };
    let known = first.areas.get(&area).copied().unwrap_or(0) != 0;
    if !known {
        return (
            Verdict::Fail,
            format!(
                "area {area} \"{name}\" is not known on the world map before the travel (what \
                 mark_area_known sets): the world map shows no button for it and refuses the \
                 travel"
            ),
        );
    }
    let (Some((map, elevation, hex)), Some(now)) = (last.map, last.area) else {
        return (
            Verdict::Fail,
            format!("probe {after} has no map or area line"),
        );
    };
    let map_name = index
        .map_stem(map)
        .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
    let mut ok = i64::from(now) == i64::from(area);
    let mut detail = format!(
        "area {area} \"{name}\" known; after the travel on {map_name} elevation {elevation} hex \
         {hex}, whose area is {now}"
    );
    if let Some(super::plan::TravelEntrance {
        slot,
        label,
        map: Some((stem, number)),
    }) = entrance
    {
        let there = i64::from(map) == i64::from(*number);
        // A satellite area's one entrance is a map of the area it shares a
        // window with (contracts 14.4), whose area the map reports: being
        // on the entrance's map is being in the area.
        let shared = there && i64::from(now) != i64::from(area);
        ok = there && (ok || shared);
        let note = if !there {
            ": not there".to_owned()
        } else if shared {
            format!(", a map of area {now} (an entrance it shares): there")
        } else {
            String::new()
        };
        detail.push_str(&format!(
            "; entrance {slot} \"{label}\" leads to `{stem}` (map {number}){note}"
        ));
    }
    if !ok && i64::from(now) != i64::from(area) {
        detail.push_str(
            "; not in the area (the journey did not end there in the wait, an encounter took \
             the party, or the world map was not reached)",
        );
    }
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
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
    out.push_str(&shortcut_line(rows));
    out
}

/// `shortcuts: <n> of <m> steps (<kind> <count>, ...)`, or `shortcuts:
/// none (a played run)`: how much of the run stood in for play.
fn shortcut_line(rows: &[Row]) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let mut actions = 0;
    for r in rows {
        // Step rows only (the run's own rows have no `do` word).
        if r.kind.starts_with("assert_") || !super::scenario::KINDS.contains(&r.kind.as_str()) {
            continue;
        }
        actions += 1;
        if super::scenario::is_shortcut(&r.kind) {
            *counts.entry(r.kind.as_str()).or_default() += 1;
        }
    }
    let total: usize = counts.values().sum();
    if total == 0 {
        return "shortcuts: none (a played run)\n".to_owned();
    }
    let mut by_count: Vec<_> = counts.into_iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let parts: Vec<String> = by_count.iter().map(|(k, n)| format!("{k} {n}")).collect();
    format!(
        "shortcuts: {total} of {actions} steps ({})\n",
        parts.join(", ")
    )
}

// ---- The stage log (`stages.json`, parity plan P0.2) ----------------------

/// The file `test-story` writes beside `evidence.json`: the quest stages,
/// objectives and ending slides each probe saw.
pub const STAGES_FILE: &str = "stages.json";
/// `stages.json`'s schema.
pub const STAGES_SCHEMA: u32 = 1;

/// The values of an objective global (`transpile::ir::objective_state`):
/// shown in the Pip-Boy, and shown struck through.
const OBJECTIVE_SHOWN: i32 = 1;
const OBJECTIVE_COMPLETED: i32 = 2;
/// The bits of a quest's flags global (`transpile::ir::quest_flags`).
const QUEST_RUNNING: i32 = 0x01;
const QUEST_COMPLETED: i32 = 0x02;
const QUEST_FAILED: i32 = 0x04;

/// A quest's state globals, as the build names them (`MF_QUEST_<Q>_*`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchQuest {
    /// `<Q>`: the quest's editor id as a global name (upper case).
    pub quest: String,
    /// `MF_QUEST_<Q>_STAGE`: the highest stage set.
    pub stage: u32,
    /// `MF_QUEST_<Q>_FLAGS`: running, completed, failed.
    pub flags: Option<u32>,
    /// `MF_QUEST_<Q>_DONE<i>`, by `i` (31 stages each).
    pub done: Vec<u32>,
    /// The quest's stage numbers, ascending: bit `k` of the done words is
    /// the `k`-th of them (empty without the build's MIR).
    pub stages: Vec<i32>,
}

/// One objective's global (`MF_QUEST_<Q>_OBJ<n>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchObjective {
    pub quest: String,
    pub objective: i32,
    pub global: u32,
}

/// One row of the layer's `data/endgame.txt` (contracts 11.18): the slide
/// shows when the global holds the value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEnding {
    /// The row's number in the file, from 1 (the show order).
    pub row: usize,
    pub global: u32,
    pub value: i32,
    pub art: String,
    pub narration: String,
}

/// The globals a stage log reads at every probe, from the build's own
/// names: every quest's stage, flags and done words, every objective, and
/// every ending slide's global. No quest is named in code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageWatch {
    pub quests: Vec<WatchQuest>,
    pub objectives: Vec<WatchObjective>,
    pub endings: Vec<WatchEnding>,
}

/// The rows of an `endgame.txt` (`<global>, <value>, <art>, <narration>`;
/// `#` starts a comment). Rows that do not parse are skipped.
pub fn parse_endgame(text: &str) -> Vec<WatchEnding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let (Some(global), Some(value)) = (
            fields.first().and_then(|f| f.parse::<u32>().ok()),
            fields.get(1).and_then(|f| f.parse::<i32>().ok()),
        ) else {
            continue;
        };
        out.push(WatchEnding {
            row: out.len() + 1,
            global,
            value,
            art: fields.get(2).copied().unwrap_or("").to_owned(),
            narration: fields.get(3).copied().unwrap_or("").to_owned(),
        });
    }
    out
}

impl StageWatch {
    /// The watch of a build's quests and globals (`story-index.json`'s
    /// `quests` and `globals`) and its `endgame.txt` rows.
    pub fn new(
        quests: &BTreeMap<String, super::index::IndexQuest>,
        globals: &BTreeMap<String, super::index::IndexGlobal>,
        endings: Vec<WatchEnding>,
    ) -> Self {
        let mut watch = StageWatch {
            endings,
            ..StageWatch::default()
        };
        for (quest, q) in quests {
            let Some(stage) = q.stage else { continue };
            watch.quests.push(WatchQuest {
                quest: quest.clone(),
                stage,
                flags: q.flags,
                done: q.done.clone(),
                stages: q.stages.clone(),
            });
        }
        for (name, g) in globals {
            let Some(rest) = name.strip_prefix("MF_QUEST_") else {
                continue;
            };
            let Some((quest, field)) = rest.rsplit_once('_') else {
                continue;
            };
            let Some(objective) = field
                .strip_prefix("OBJ")
                .and_then(|n| n.parse::<i32>().ok())
            else {
                continue;
            };
            if !quests.contains_key(quest) {
                continue;
            }
            watch.objectives.push(WatchObjective {
                quest: quest.to_owned(),
                objective,
                global: g.index,
            });
        }
        watch
            .objectives
            .sort_by(|a, b| (&a.quest, a.objective).cmp(&(&b.quest, b.objective)));
        watch
    }

    /// [`StageWatch::new`] for a build: its index, and `data/endgame.txt`
    /// of its layer (`layer`: the folder holding `vault-mod.toml`) when it
    /// has one.
    pub fn read(index: &super::index::StoryIndex, layer: &std::path::Path) -> Self {
        let endings = std::fs::read(layer.join("data").join("endgame.txt"))
            .map(|b| parse_endgame(&b.iter().map(|&c| char::from(c)).collect::<String>()))
            .unwrap_or_default();
        Self::new(&index.quests, &index.globals, endings)
    }

    /// Every global the watch reads, in its order (quests, then endings,
    /// then objectives), each once.
    pub fn globals(&self) -> Vec<u32> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        let quests = self.quests.iter().flat_map(|q| {
            std::iter::once(q.stage)
                .chain(q.flags)
                .chain(q.done.iter().copied().filter(|g| *g != u32::MAX))
        });
        let endings = self.endings.iter().map(|e| e.global);
        let objectives = self.objectives.iter().map(|o| o.global);
        for g in quests.chain(endings).chain(objectives) {
            if seen.insert(g) {
                out.push(g);
            }
        }
        out
    }

    /// Adds the watch's globals to a probe's reads, after those it has,
    /// while the probe stays within [`emit::probe::MAX_VALUES`]; the
    /// number of globals left out (0 when all fit).
    pub fn extend_probe(&self, spec: &mut emit::probe::ProbeSpec) -> usize {
        let used = spec.globals.len()
            + spec.items.len()
            + spec.skills.len()
            + spec.areas.len()
            + spec.sets.iter().map(Vec::len).sum::<usize>()
            + spec.objects.iter().map(Vec::len).sum::<usize>()
            + spec.marks.iter().map(Vec::len).sum::<usize>()
            + spec.equipped.len()
            + spec.equips.iter().map(Vec::len).sum::<usize>()
            + spec.kills.iter().map(Vec::len).sum::<usize>();
        let mut room = emit::probe::MAX_VALUES.saturating_sub(used);
        let have: std::collections::BTreeSet<u32> = spec.globals.iter().copied().collect();
        let mut left_out = 0;
        for g in self.globals() {
            if have.contains(&g) {
                continue;
            }
            if room == 0 {
                left_out += 1;
                continue;
            }
            spec.globals.push(g);
            room -= 1;
        }
        left_out
    }
}

/// What one probe showed of one quest. A field is `None` when the probe
/// did not read its global.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuestSeen {
    /// The highest stage set (`None` also when it reads 0 and no done bit
    /// says stage 0 is set: 0 is the global's start value).
    pub stage: Option<i32>,
    /// The stages whose done bit is set (only when every done word was
    /// read and the stage list is known).
    pub done: Option<Vec<i32>>,
    pub running: Option<bool>,
    pub completed: Option<bool>,
    pub failed: Option<bool>,
}

/// An objective a probe saw shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectiveSeen {
    pub quest: String,
    pub objective: i32,
    /// Shown struck through.
    pub completed: bool,
}

/// One probe's stages, objectives and ending slides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageProbe {
    /// The press, from 1.
    pub probe: u32,
    /// The first step that reads this press.
    pub step: Option<String>,
    /// Quests with any state: a stage set, a done bit, a flag.
    pub quests: BTreeMap<String, QuestSeen>,
    pub objectives: Vec<ObjectiveSeen>,
    /// The `endgame.txt` rows (from 1) whose global holds their value: the
    /// slides the slideshow would show from this state.
    pub endings: Vec<usize>,
}

/// One ending slide a run earned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndingSeen {
    pub row: usize,
    pub art: String,
    pub narration: String,
}

/// What the whole run reached: the union over its probes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageReached {
    /// Per quest, every stage seen set (a done bit, or the highest stage).
    pub quests: BTreeMap<String, Vec<i32>>,
    /// Quests seen completed or failed (their flags global).
    pub completed: Vec<String>,
    pub failed: Vec<String>,
    /// `<Q>/<n>`: objectives seen shown, and seen completed.
    pub objectives_shown: Vec<String>,
    pub objectives_completed: Vec<String>,
    pub endings: Vec<EndingSeen>,
}

/// `stages.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageLog {
    pub schema: u32,
    pub scenario: String,
    /// The build's game id (`falloutnv`, `fallout3`).
    pub game: String,
    /// A played run (`"no_shortcuts": true`).
    pub played: bool,
    /// Globals the watch asked for, and how many the probe had no room
    /// for (their quests read as unknown).
    pub watched: usize,
    pub left_out: usize,
    pub probes: Vec<StageProbe>,
    pub reached: StageReached,
}

/// The first step label reading each probe press.
pub fn probe_labels(plan: &RunPlan) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for step in &plan.steps {
        if let Some(p) = step.probe {
            out.entry(p).or_insert_with(|| step.label.trim().to_owned());
        }
    }
    out
}

/// One quest as a complete probe read it.
fn quest_seen(q: &WatchQuest, read: &ProbeRead) -> QuestSeen {
    let mut seen = QuestSeen::default();
    let done_words: Option<Vec<i32>> = q
        .done
        .iter()
        .map(|g| read.globals.get(g).copied())
        .collect();
    if let Some(words) = done_words
        && !q.stages.is_empty()
        && !q.done.is_empty()
    {
        let mut done = Vec::new();
        for (k, stage) in q.stages.iter().enumerate() {
            let word = words
                .get(k / super::index::STAGE_BITS)
                .copied()
                .unwrap_or(0);
            if word & (1 << (k % super::index::STAGE_BITS)) != 0 {
                done.push(*stage);
            }
        }
        seen.done = Some(done);
    }
    if let Some(&value) = read.globals.get(&q.stage) {
        let zero_done = seen.done.as_ref().is_some_and(|d| d.contains(&0));
        if value != 0 || zero_done {
            seen.stage = Some(value);
        }
    }
    if let Some(&flags) = q.flags.as_ref().and_then(|g| read.globals.get(g)) {
        seen.running = Some(flags & QUEST_RUNNING != 0);
        seen.completed = Some(flags & QUEST_COMPLETED != 0);
        seen.failed = Some(flags & QUEST_FAILED != 0);
    }
    seen
}

fn has_state(seen: &QuestSeen) -> bool {
    seen.stage.is_some()
        || seen.done.as_ref().is_some_and(|d| !d.is_empty())
        || seen.running == Some(true)
        || seen.completed == Some(true)
        || seen.failed == Some(true)
}

/// The stage log of a run: per complete probe, the quests with any state,
/// the objectives shown and the ending slides whose condition holds, and
/// their union. Only what the probes read is reported: a quest whose
/// globals no probe read is absent, never guessed.
pub fn stage_log(
    scenario: &str,
    game: &str,
    played: bool,
    watch: &StageWatch,
    labels: &BTreeMap<u32, String>,
    evidence: &Evidence,
) -> StageLog {
    let mut log = StageLog {
        schema: STAGES_SCHEMA,
        scenario: scenario.to_owned(),
        game: game.to_owned(),
        played,
        watched: watch.globals().len(),
        ..StageLog::default()
    };
    let mut quests: BTreeMap<String, std::collections::BTreeSet<i32>> = BTreeMap::new();
    let mut completed = std::collections::BTreeSet::new();
    let mut failed = std::collections::BTreeSet::new();
    let mut shown = std::collections::BTreeSet::new();
    let mut struck = std::collections::BTreeSet::new();
    let mut endings = std::collections::BTreeSet::new();
    for (&press, read) in &evidence.probes {
        if !read.complete {
            continue;
        }
        let mut probe = StageProbe {
            probe: press,
            step: labels.get(&press).cloned(),
            ..StageProbe::default()
        };
        for q in &watch.quests {
            let seen = quest_seen(q, read);
            if !has_state(&seen) {
                continue;
            }
            let stages = quests.entry(q.quest.clone()).or_default();
            stages.extend(seen.stage);
            stages.extend(seen.done.iter().flatten().copied());
            if seen.completed == Some(true) {
                completed.insert(q.quest.clone());
            }
            if seen.failed == Some(true) {
                failed.insert(q.quest.clone());
            }
            probe.quests.insert(q.quest.clone(), seen);
        }
        for o in &watch.objectives {
            let Some(&value) = read.globals.get(&o.global) else {
                continue;
            };
            if value < OBJECTIVE_SHOWN {
                continue;
            }
            let done = value >= OBJECTIVE_COMPLETED;
            let key = format!("{}/{}", o.quest, o.objective);
            shown.insert(key.clone());
            if done {
                struck.insert(key);
            }
            probe.objectives.push(ObjectiveSeen {
                quest: o.quest.clone(),
                objective: o.objective,
                completed: done,
            });
        }
        for e in &watch.endings {
            if e.value != 0 && read.globals.get(&e.global) == Some(&e.value) {
                probe.endings.push(e.row);
                endings.insert(e.row);
            }
        }
        log.probes.push(probe);
    }
    log.reached = StageReached {
        quests: quests
            .into_iter()
            .map(|(q, s)| (q, s.into_iter().collect()))
            .collect(),
        completed: completed.into_iter().collect(),
        failed: failed.into_iter().collect(),
        objectives_shown: shown.into_iter().collect(),
        objectives_completed: struck.into_iter().collect(),
        endings: watch
            .endings
            .iter()
            .filter(|e| endings.contains(&e.row))
            .map(|e| EndingSeen {
                row: e.row,
                art: e.art.clone(),
                narration: e.narration.clone(),
            })
            .collect(),
    };
    log
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(message: &str) -> String {
        serde_json::json!({"level": "DEBUG", "fields": {"message": message}, "target": "vault_debug"})
            .to_string()
    }

    #[test]
    fn fight_rows_are_read_and_judged() {
        let stdout = concat!(
            "not json\n",
            r#"{"commands":9,"fights":[{"command_id":4,"result":"won","ticks":812,"rounds":3,"player_hp":31,"killed":[17,18]},"#,
            r#"{"command_id":7,"result":"died","ticks":90,"rounds":1,"player_hp":0,"killed":[]}]}"#,
            "\n"
        );
        let mut e = Evidence {
            fights: fights(stdout),
            ..Evidence::default()
        };
        assert_eq!(e.fights.len(), 2);
        assert_eq!(e.fights[&4].killed, vec![17, 18]);
        let (v, detail) = fight_row(4, None, false, &e);
        assert_eq!(v, Verdict::Pass, "{detail}");
        assert!(
            detail.contains("player HP 31") && detail.contains("2 killed"),
            "{detail}"
        );
        assert_eq!(
            fight_row(7, None, false, &e).0,
            Verdict::Fail,
            "a death fails"
        );
        assert_eq!(fight_row(7, Some("died"), false, &e).0, Verdict::Pass);
        assert_eq!(fight_row(4, Some("no_combat"), false, &e).0, Verdict::Fail);
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Pass);
        assert_eq!(fight_row(7, Some(FIGHT_ALIVE), false, &e).0, Verdict::Fail);
        e.fights.get_mut(&4).unwrap().result = "no_combat".into();
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Pass);
        assert_eq!(
            fight_row(4, None, false, &e).0,
            Verdict::Fail,
            "none started"
        );
        let hp = std::mem::replace(&mut e.fights.get_mut(&4).unwrap().player_hp, 0);
        for end_combat in [false, true] {
            assert_eq!(
                fight_row(4, Some(FIGHT_ALIVE), end_combat, &e).0,
                Verdict::Fail,
                "no fight is left because the player is dead"
            );
        }
        e.fights.get_mut(&4).unwrap().player_hp = hp;
        e.fights.get_mut(&4).unwrap().result = "timeout".into();
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Fail);
        let (v, detail) = fight_row(4, Some(FIGHT_ALIVE), true, &e);
        assert_eq!(v, Verdict::Pass);
        assert!(detail.contains("asks to end combat"), "{detail}");
        assert_eq!(
            fight_row(7, Some(FIGHT_ALIVE), true, &e).0,
            Verdict::Fail,
            "a death still fails"
        );
        e.fights.clear();
        let (v, detail) = fight_row(4, None, false, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(detail.contains("no `fights` row"), "{detail}");
    }

    #[test]
    fn probe_lines_and_outcomes_are_read() {
        let text = [
            r#"{"level":"INFO","fields":{"message":"interactive map preview loaded","map":"maps/town.map","objects":3},"target":"x"}"#.to_owned(),
            r#"{"level":"INFO","fields":{"message":"debug command applied","command":"teleport"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"debug command refused","command":"spawn","error":"no such PID"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"x"},"target":"y"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"program refused: bad word"},"target":"y"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"scripts/q.int: mod script from layer \"mods/m\" refused at load (fallout2 + sfall table): 1 finding: merge conflict x1"},"target":"y"}"#.to_owned(),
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
        // The program refused, and the script refused at load (also a
        // diagnostic).
        assert_eq!(e.refusals.len(), 2);
        assert!(e.refusals[1].1.contains("q.int"));
        assert_eq!(e.diagnostics.len(), 2);
        let p = &e.probes[&1];
        assert!(p.complete);
        assert_eq!(p.map, Some((150, 0, 20100)));
        assert_eq!(p.globals[&700], 20);
        assert_eq!(p.items[&41], 2);
        assert_eq!(p.sets, vec![(12, 45, 100)]);
        assert_eq!(e.mod_log, vec!["mojave: hello"]);
    }

    use super::super::index::{IndexMap, StoryIndex};
    use super::super::plan::{Candidate, StepPlan};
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
            equip: None,
            fight: None,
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
    /// two of PID 41, areas 48 and 49 known and 0 not, the map's area 49, object 7
    /// shown, 8 hidden, 10 shown on elevation 1, 9 absent; probe 2 on map
    /// 151 in area 49; one refusal after the probes.
    fn evidence() -> Evidence {
        let object = |found, pid, flags, elevation| ObjectRead {
            found,
            pid,
            flags,
            elevation,
            hex: 20_104,
        };
        let mut probes = BTreeMap::new();
        probes.insert(
            1,
            ProbeRead {
                map: Some((150, 0, 20100)),
                globals: [(700, 30), (701, 0b1010)].into_iter().collect(),
                items: [(41, 2)].into_iter().collect(),
                skills: BTreeMap::new(),
                sets: vec![(12, 20, 60)],
                areas: [(0, 0), (48, 1), (49, 1)].into_iter().collect(),
                area: Some(49),
                equipped: [(890, 0), (41, NO_SLOT)].into_iter().collect(),
                equips: vec![(890, true, NO_SLOT, 0), (41, true, NO_SLOT, NO_SLOT)],
                kills: vec![(7, true)],
                objects: [
                    (7, object(true, 0x0100_0001, 0, 0)),
                    (8, object(true, 0x0100_0001, FLAG_HIDDEN | 0x10, 0)),
                    (9, object(false, 0, 0, -1)),
                    (10, object(true, 0x0100_0001, 0, 1)),
                ]
                .into_iter()
                .collect(),
                complete: true,
                line: 10,
            },
        );
        probes.insert(
            2,
            ProbeRead {
                map: Some((151, 0, 18000)),
                area: Some(49),
                areas: [(0, 0), (49, 1)].into_iter().collect(),
                complete: true,
                line: 12,
                ..ProbeRead::default()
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
            maps: vec![
                IndexMap {
                    stem: "town".to_owned(),
                    number: 150,
                    file: "maps/town.map".to_owned(),
                },
                IndexMap {
                    stem: "bar".to_owned(),
                    number: 151,
                    file: "maps/bar.map".to_owned(),
                },
            ],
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

    fn candidate(reference: &str, map: &str, number: u32, id: u32) -> Candidate {
        Candidate {
            reference: reference.to_owned(),
            map: map.to_owned(),
            map_number: number,
            id: Ok(id),
            pid: Some(0x0100_0001),
            hex: 20_104,
            elevation: 0,
            presence: reference.contains('@'),
        }
    }

    #[test]
    fn visibility_area_and_travel_checks_read_their_probes() {
        let e = evidence();
        let visible = |candidates: Vec<Candidate>| Check::Visible {
            target: "a.esm:000001".to_owned(),
            candidates,
        };
        let known = |area, known| Check::AreaKnown {
            area,
            name: "A".to_owned(),
            known,
        };
        let travel = |area, entrance: Option<u32>, before, after| Check::Travel {
            area,
            name: "A".to_owned(),
            entrance: entrance.map(|n| super::super::plan::TravelEntrance {
                slot: 0,
                label: "Gate".to_owned(),
                map: Some(("bar".to_owned(), n)),
            }),
            before,
            after,
        };
        let pass = vec![
            // The shown original on the player's map.
            visible(vec![candidate("a.esm:000001", "town", 150, 7)]),
            // A hidden copy beside a shown one: the shown one counts.
            visible(vec![
                candidate("a.esm:000001", "town", 150, 8),
                candidate("a.esm:000001@town", "town", 150, 7),
                candidate("a.esm:000001@bar", "bar", 151, 9),
            ]),
            known(49, true),
            known(0, false),
            travel(49, Some(151), 1, 2),
            travel(49, None, 1, 2),
            // A satellite area (48) entered at its entrance, a map of the
            // area (49) it shares a window with.
            travel(48, Some(151), 1, 2),
        ];
        let got = verdicts(pass, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Pass),
            "{got:?}"
        );
        let fail = vec![
            // Hidden: the presence copy written hidden that never shows.
            visible(vec![candidate("a.esm:000001@town", "town", 150, 8)]),
            // On another elevation than the player.
            visible(vec![candidate("a.esm:000001", "town", 150, 10)]),
            // Not in the world any more.
            visible(vec![candidate("a.esm:000001", "town", 150, 9)]),
            // Placed only on another map.
            visible(vec![candidate("a.esm:000001", "bar", 151, 7)]),
            // The id holds an object of another PID.
            visible(vec![Candidate {
                pid: Some(0x0500_0009),
                ..candidate("a.esm:000001", "town", 150, 7)
            }]),
            known(49, false),
            known(0, true),
            // Not known before: the world map refuses it.
            travel(0, None, 1, 2),
            // Known, but the player is not on the entrance's map.
            travel(49, Some(150), 1, 2),
            // Known, but the map after is not in the area.
            travel(48, None, 1, 2),
        ];
        let rows = {
            let steps = fail
                .into_iter()
                .enumerate()
                .map(|(k, c)| step(k + 1, Some(c)))
                .collect();
            evaluate(&plan(steps), &index(), &e)
        };
        for row in &rows[..rows.len() - 1] {
            assert_eq!(row.verdict, Verdict::Fail, "{row:?}");
        }
        assert!(rows[0].detail.contains("HIDDEN"), "{}", rows[0].detail);
        assert!(
            rows[3].detail.contains("no placed entry"),
            "{}",
            rows[3].detail
        );
        assert!(rows[7].detail.contains("not known"), "{}", rows[7].detail);
        assert!(
            rows[9].detail.contains("not in the area"),
            "{}",
            rows[9].detail
        );
        // A travel whose exit teleport was refused fails on that.
        let mut refused = evidence();
        refused.debug = vec![(true, "teleport: no hex".to_owned())];
        let mut s = step(1, Some(travel(49, None, 1, 2)));
        s.debug = vec![0];
        let rows = evaluate(&plan(vec![s]), &index(), &refused);
        assert_eq!(rows[0].verdict, Verdict::Fail);
        assert!(rows[0].detail.contains("refused"));
    }

    #[test]
    fn equip_steps_and_assertions_read_the_slots() {
        let e = evidence();
        let equipped = |pid, equipped| Check::Equipped {
            item: "a.esm:000009".to_owned(),
            pid,
            equipped,
        };
        let got = verdicts(
            vec![
                equipped(890, true),
                equipped(41, false),
                equipped(890, false),
                equipped(41, true),
                // Not read at that probe.
                equipped(7, true),
            ],
            &e,
        );
        assert_eq!(
            got,
            vec![
                Verdict::Pass,
                Verdict::Pass,
                Verdict::Fail,
                Verdict::Fail,
                Verdict::Fail,
                Verdict::Pass
            ]
        );
        // Put on: 890 went on; 41 is carried twice (PID 41's count) but
        // stayed off; taking 890 off read nothing at that probe.
        let mut on = step(1, None);
        on.equip = Some((890, true));
        let mut stuck = step(2, None);
        stuck.equip = Some((41, true));
        let mut off = step(3, None);
        off.equip = Some((890, false));
        let rows = evaluate(&plan(vec![on, stuck, off]), &index(), &e);
        let got: Vec<Verdict> = rows.iter().map(|r| r.verdict).collect();
        assert_eq!(
            got,
            vec![Verdict::Pass, Verdict::Fail, Verdict::Fail, Verdict::Pass]
        );
        assert!(
            rows[0].detail.contains("worn (slot 0)"),
            "{}",
            rows[0].detail
        );
        assert!(
            rows[1].detail.contains("did not put it on"),
            "{}",
            rows[1].detail
        );
        assert!(
            rows[2].detail.contains("no probe output"),
            "{}",
            rows[2].detail
        );
        // Taken off: after reads no slot.
        let mut later = evidence();
        later
            .probes
            .get_mut(&1)
            .unwrap()
            .equips
            .push((890, false, 0, NO_SLOT));
        let mut off = step(1, None);
        off.equip = Some((890, false));
        let rows = evaluate(&plan(vec![off]), &index(), &later);
        assert_eq!(rows[0].verdict, Verdict::Pass, "{}", rows[0].detail);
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
        assert!(
            text.ends_with("checks failed\n") || text.contains("\nshortcuts: "),
            "{text}"
        );
    }

    /// A build's names for two quests, an objective each (and one of no
    /// quest), and three slide rows.
    fn stage_watch() -> StageWatch {
        use super::super::index::IndexGlobal;
        let names = [
            ("MF_QUEST_ALPHA_STAGE", 10),
            ("MF_QUEST_ALPHA_FLAGS", 11),
            ("MF_QUEST_ALPHA_DONE0", 12),
            ("MF_QUEST_ALPHA_PEND0", 13),
            ("MF_QUEST_ALPHA_OBJ10", 14),
            ("MF_QUEST_BETA_STAGE", 20),
            ("MF_QUEST_BETA_FLAGS", 21),
            ("MF_QUEST_BETA_DONE0", 22),
            ("MF_QUEST_BETA_OBJ5", 23),
            ("MF_QUEST_GHOST_OBJ1", 24),
            ("GVAR_OTHER", 30),
        ];
        let globals: BTreeMap<String, IndexGlobal> = names
            .iter()
            .map(|(n, i)| {
                (
                    (*n).to_owned(),
                    IndexGlobal {
                        index: *i,
                        initial: 0,
                    },
                )
            })
            .collect();
        let mut quests = super::super::index::quests_of(&globals);
        quests.get_mut("ALPHA").unwrap().stages = vec![0, 10, 20];
        quests.get_mut("BETA").unwrap().stages = vec![5, 50];
        let endings = parse_endgame(
            "# The endgame slides: global, value, art, narration\n40, 1, ends001, endn001\n\
             40, 2, ends002, endn002\n41, 1, ends001, endn003\nnot a row\n",
        );
        StageWatch::new(&quests, &globals, endings)
    }

    #[test]
    fn the_stage_watch_comes_from_the_build_names_and_fits_the_probe() {
        let watch = stage_watch();
        assert_eq!(
            watch
                .quests
                .iter()
                .map(|q| q.quest.as_str())
                .collect::<Vec<_>>(),
            ["ALPHA", "BETA"]
        );
        // GHOST has no stage global: not a quest of the build.
        assert_eq!(
            watch
                .objectives
                .iter()
                .map(|o| (o.quest.as_str(), o.objective, o.global))
                .collect::<Vec<_>>(),
            [("ALPHA", 10, 14), ("BETA", 5, 23)]
        );
        assert_eq!(watch.endings.len(), 3);
        assert_eq!(watch.endings[2].row, 3);
        assert_eq!(watch.endings[2].narration, "endn003");
        assert_eq!(
            watch.globals(),
            vec![10, 11, 12, 20, 21, 22, 40, 41, 14, 23]
        );
        let mut spec = emit::probe::ProbeSpec {
            globals: vec![11, 99],
            ..emit::probe::ProbeSpec::default()
        };
        assert_eq!(watch.extend_probe(&mut spec), 0);
        assert_eq!(
            spec.globals,
            vec![11, 99, 10, 12, 20, 21, 22, 40, 41, 14, 23]
        );
        // A probe with no room keeps what it has and counts the rest.
        let mut full = emit::probe::ProbeSpec {
            items: (0..emit::probe::MAX_VALUES as u32 - 2).collect(),
            ..emit::probe::ProbeSpec::default()
        };
        assert_eq!(watch.extend_probe(&mut full), 8);
        assert_eq!(full.globals, vec![10, 11]);
    }

    #[test]
    fn a_stage_log_reports_only_what_the_probes_read() {
        let watch = stage_watch();
        let read = |complete: bool, globals: &[(u32, i32)]| ProbeRead {
            complete,
            globals: globals.iter().copied().collect(),
            ..ProbeRead::default()
        };
        let mut e = Evidence::default();
        // Probe 1: nothing started; ALPHA's stage 0 is done (bit 0).
        e.probes.insert(
            1,
            read(
                true,
                &[(10, 0), (11, 0), (12, 0b1), (20, 0), (40, 0), (41, 0)],
            ),
        );
        // Probe 2: ALPHA at 20 (stages 0 and 20 done), running, its
        // objective shown; BETA completed, its objective struck; slide 2.
        e.probes.insert(
            2,
            read(
                true,
                &[
                    (10, 20),
                    (11, 0x01),
                    (12, 0b101),
                    (14, 1),
                    (20, 50),
                    (21, 0x02),
                    (23, 2),
                    (40, 2),
                    (41, 0),
                ],
            ),
        );
        // Probe 3 never finished: not read.
        e.probes.insert(3, read(false, &[(41, 1)]));
        let labels = BTreeMap::from([(2, "7 at the end".to_owned())]);
        let log = stage_log("t", "falloutnv", true, &watch, &labels, &e);
        assert_eq!(log.schema, STAGES_SCHEMA);
        assert!(log.played);
        assert_eq!(log.watched, 10);
        assert_eq!(log.probes.len(), 2);
        let first = &log.probes[0].quests["ALPHA"];
        assert_eq!(first.stage, Some(0), "stage 0 shows by its done bit");
        assert_eq!(first.done, Some(vec![0]));
        assert!(!log.probes[0].quests.contains_key("BETA"), "no state");
        let second = &log.probes[1];
        assert_eq!(second.step.as_deref(), Some("7 at the end"));
        assert_eq!(second.quests["ALPHA"].done, Some(vec![0, 20]));
        assert_eq!(second.quests["ALPHA"].running, Some(true));
        // BETA's done word was not read: its done stages are unknown.
        assert_eq!(second.quests["BETA"].done, None);
        assert_eq!(second.quests["BETA"].completed, Some(true));
        assert_eq!(second.endings, vec![2]);
        assert_eq!(log.reached.quests["ALPHA"], vec![0, 20]);
        assert_eq!(log.reached.quests["BETA"], vec![50]);
        assert_eq!(log.reached.completed, vec!["BETA"]);
        assert_eq!(log.reached.objectives_shown, vec!["ALPHA/10", "BETA/5"]);
        assert_eq!(log.reached.objectives_completed, vec!["BETA/5"]);
        assert_eq!(
            log.reached.endings,
            vec![EndingSeen {
                row: 2,
                art: "ends002".to_owned(),
                narration: "endn002".to_owned()
            }]
        );
        // The file reads back.
        let text = serde_json::to_string(&log).unwrap();
        let back: StageLog = serde_json::from_str(&text).unwrap();
        assert_eq!(back, log);
        // An older evidence.json (no later fields) still reads.
        let old: Evidence =
            serde_json::from_str(r#"{"probes": {"4": {"complete": true, "globals": {"10": 3}}}}"#)
                .unwrap();
        assert_eq!(old.probes[&4].globals[&10], 3);
    }

    #[test]
    fn probe_labels_name_the_first_step_reading_each_press() {
        let mut a = step(1, None);
        a.probe = Some(1);
        a.label = " 1 first".to_owned();
        let mut b = step(2, None);
        b.probe = Some(1);
        let mut c = step(3, None);
        c.probe = Some(2);
        c.label = " 3 third".to_owned();
        let labels = probe_labels(&plan(vec![a, b, c]));
        assert_eq!(labels[&1], "1 first");
        assert_eq!(labels[&2], "3 third");
    }
}
