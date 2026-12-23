//! The eleven dimensions (parity plan §3), each a pure function of the
//! values [`super::sources`] reads. A count whose data does not exist is
//! reported as not measured, with the reason; none is guessed.

use std::collections::{BTreeMap, BTreeSet};

use super::load::ProgramSize;
use super::sources::{Bundles, MainQuests, MirFacts, QuestInfo, RunSeen, ScenarioInfo, SimSummary};
use super::{ALL, Dimension, Part, Row, Score, Status};
use crate::story::evidence::WatchEnding;
use crate::story::scenario;
use crate::world::voice::WorldVoiceIndex;

fn part(name: impl Into<String>, count: u64) -> Part {
    Part {
        name: name.into(),
        count,
    }
}

/// The rows of a per-file count: one per content file (in load order, then
/// any other file met), then `all`.
fn per_file(
    files: &[String],
    label: &str,
    mut make: impl FnMut(Option<&str>) -> Score,
    extra: impl IntoIterator<Item = String>,
) -> Vec<Row> {
    let mut order: Vec<String> = files.to_vec();
    for f in extra {
        if !f.is_empty() && !order.contains(&f) {
            order.push(f);
        }
    }
    let mut rows: Vec<Row> = order
        .iter()
        .map(|f| Row::new(f, label, make(Some(f))))
        .collect();
    rows.push(Row::new(ALL, label, make(None)));
    rows
}

/// `fnv` or `fo3` for a game id (`falloutnv`, `fallout3`).
fn short_of(game: &str) -> Option<&'static str> {
    game.parse::<crate::GameVariant>()
        .ok()
        .map(crate::source::short_id)
}

fn in_file(file: Option<&str>, of: &str) -> bool {
    file.is_none_or(|f| f == of)
}

/// The quests the main-quest dimension counts, and the rule that chose
/// them. A list given wins (matched by editor id, any case); without one,
/// the player-visible quests that a log entry's next-quest link joins (the
/// data's own storyline links), a provisional set.
pub fn main_quest_set<'a>(
    quests: &'a [QuestInfo],
    list: Option<&MainQuests>,
) -> (Vec<&'a QuestInfo>, String) {
    if let Some(list) = list {
        let wanted: BTreeSet<(String, String)> = list
            .content
            .iter()
            .flat_map(|c| {
                c.main_quests
                    .iter()
                    .map(|q| (c.file.to_ascii_lowercase(), q.to_ascii_lowercase()))
            })
            .collect();
        let set = quests
            .iter()
            .filter(|q| wanted.contains(&(q.file(), q.editor_id.to_ascii_lowercase())))
            .collect();
        return (set, "the --main-quests list".to_owned());
    }
    let mut linked: BTreeSet<&str> = BTreeSet::new();
    for q in quests {
        for n in &q.next {
            linked.insert(q.form.as_str());
            linked.insert(n.as_str());
        }
    }
    let set = quests
        .iter()
        .filter(|q| q.visible() && linked.contains(q.form.as_str()))
        .collect();
    (
        set,
        "provisional: the player-visible quests a log entry's next-quest link joins (no \
         --main-quests list given)"
            .to_owned(),
    )
}

/// The runs of the world's game.
fn runs_of<'a>(runs: &'a [RunSeen], game: &str) -> Vec<&'a RunSeen> {
    runs.iter()
        .filter(|r| r.game.is_empty() || r.game == game)
        .collect()
}

fn evidence_note(runs: &[&RunSeen]) -> Option<String> {
    let old = runs.iter().filter(|r| r.source == "evidence.json").count();
    (old > 0).then(|| {
        format!(
            "{old} of {} runs have no stages.json (made before P0.2): only the globals their \
             assertions read are known, so a stage they passed without asserting is not counted",
            runs.len()
        )
    })
}

/// The stages of a quest some run reached.
fn reached_stages(runs: &[&RunSeen], key: &str) -> BTreeSet<i32> {
    runs.iter()
        .flat_map(|r| r.log.reached.quests.get(key).into_iter().flatten().copied())
        .collect()
}

fn completed_in(runs: &[&RunSeen], q: &QuestInfo) -> bool {
    let key = q.key();
    let (completing, _) = q.completing();
    runs.iter().any(|r| {
        r.log.reached.completed.contains(&key)
            || r.log
                .reached
                .quests
                .get(&key)
                .is_some_and(|s| s.iter().any(|x| completing.contains(x)))
    })
}

/// Dimension 1, Main quest played: main-quest stages a played run reaches.
pub fn main_quest(
    mir: &MirFacts,
    list: Option<&MainQuests>,
    runs: &[RunSeen],
    runs_given: bool,
) -> Dimension {
    let (set, rule) = main_quest_set(&mir.quests, list);
    let runs = runs_of(runs, &mir.game);
    let played: Vec<&RunSeen> = runs.iter().copied().filter(|r| r.played).collect();
    let mut notes = vec![format!("Main quests: {rule}.")];
    notes.extend(evidence_note(&runs));
    let measured = runs_given && !set.is_empty();
    let rows = per_file(
        &mir.files,
        "main-quest stages played",
        |file| {
            let quests: Vec<&&QuestInfo> =
                set.iter().filter(|q| in_file(file, &q.file())).collect();
            let total: u64 = quests.iter().map(|q| q.stages.len() as u64).sum();
            if !runs_given {
                return Score::not_measured("no story-run evidence given (--runs)").with_of(total);
            }
            let mut parts = Vec::new();
            let mut value = 0;
            for q in &quests {
                let seen = reached_stages(&played, &q.key());
                let n = q.stages.iter().filter(|s| seen.contains(&s.index)).count() as u64;
                value += n;
                parts.push(part(
                    format!("{} ({} stages)", q.editor_id, q.stages.len()),
                    n,
                ));
            }
            Score::of(value, total).with_parts(parts)
        },
        set.iter().map(|q| q.file()),
    );
    if played.is_empty() && runs_given {
        notes.push("No played run (`no_shortcuts`) among the runs given.".to_owned());
    }
    Dimension {
        number: 1,
        key: "main_quest_played",
        title: "Main quest played",
        status: if !measured {
            Status::NotMeasured
        } else if list.is_none() || runs.iter().any(|r| r.source == "evidence.json") {
            Status::Partial
        } else {
            Status::Measured
        },
        measure: "stages of the main quests that a played run reached, of all their stages"
            .to_owned(),
        rows,
        notes,
    }
}

/// Dimension 2, Quests completable: player-visible quests whose completing stage a
/// run reaches, played and with shortcuts.
pub fn quests_completable(
    mir: &MirFacts,
    scenarios: &[ScenarioInfo],
    runs: &[RunSeen],
    runs_given: bool,
) -> Dimension {
    let runs = runs_of(runs, &mir.game);
    let played: Vec<&RunSeen> = runs.iter().copied().filter(|r| r.played).collect();
    let visible: Vec<&QuestInfo> = mir.quests.iter().filter(|q| q.visible()).collect();
    let short = short_of(&mir.game);
    let asserted: BTreeSet<(String, i32)> = scenarios
        .iter()
        .filter(|s| s.game.as_deref() == short)
        .flat_map(|s| {
            s.asserted
                .iter()
                .filter(|a| a.2)
                .map(|a| (transpile::ir::global_name(&a.0), a.1))
        })
        .collect();
    let rows = per_file(
        &mir.files,
        "player-visible quests completed",
        |file| {
            let quests: Vec<&&QuestInfo> = visible
                .iter()
                .filter(|q| in_file(file, &q.file()))
                .collect();
            let of = quests.len() as u64;
            let fallback = quests.iter().filter(|q| !q.completing().1).count() as u64;
            let by_assert = quests
                .iter()
                .filter(|q| {
                    let (c, _) = q.completing();
                    asserted
                        .iter()
                        .any(|(k, s)| *k == q.key() && c.iter().any(|x| x <= s))
                })
                .count() as u64;
            let mut parts = vec![
                part("asserted complete by a scenario file (not run)", by_assert),
                part(
                    "no completing log entry in the data (last stage used)",
                    fallback,
                ),
            ];
            if !runs_given {
                return Score::not_measured("no story-run evidence given (--runs)")
                    .with_of(of)
                    .with_parts(parts);
            }
            let any = quests.iter().filter(|q| completed_in(&runs, q)).count() as u64;
            let play = quests.iter().filter(|q| completed_in(&played, q)).count() as u64;
            parts.insert(0, part("played", play));
            parts.insert(1, part("with shortcuts only", any - play));
            Score::of(any, of).with_parts(parts)
        },
        visible.iter().map(|q| q.file()),
    );
    let mut notes = vec![
        "Player-visible: a quest record with a name and at least one objective (what gets a \
         Pip-Boy journal). Completed: its flags global's completed bit, or a completing stage \
         seen set; a completing stage is one with a \"complete quest\" log entry, else the \
         quest's last stage."
            .to_owned(),
    ];
    notes.extend(evidence_note(&runs));
    Dimension {
        number: 2,
        key: "quests_completable",
        title: "Quests completable",
        status: if !runs_given {
            Status::NotMeasured
        } else if runs.iter().any(|r| r.source == "evidence.json") {
            Status::Partial
        } else {
            Status::Measured
        },
        measure: "player-visible quests some run completed, of all of them".to_owned(),
        rows,
        notes,
    }
}

/// An ending slide row and the content file of its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndingRow {
    pub row: WatchEnding,
    pub file: String,
}

/// Dimension 3, Endings: slides played runs earned, of the slides in the data.
pub fn endings(
    files: &[String],
    game: &str,
    rows: &[EndingRow],
    runs: &[RunSeen],
    runs_given: bool,
) -> Dimension {
    let runs = runs_of(runs, game);
    let earned = |played: bool| -> BTreeSet<usize> {
        runs.iter()
            .filter(|r| r.played || !played)
            .flat_map(|r| r.log.reached.endings.iter().map(|e| e.row))
            .collect()
    };
    let (by_play, by_any) = (earned(true), earned(false));
    let table = per_file(
        files,
        "ending slides earned in play",
        |file| {
            let mine: Vec<&EndingRow> = rows.iter().filter(|r| in_file(file, &r.file)).collect();
            let of = mine.len() as u64;
            if !runs_given {
                return Score::not_measured("no story-run evidence given (--runs)").with_of(of);
            }
            let play = mine.iter().filter(|r| by_play.contains(&r.row.row)).count() as u64;
            let any = mine.iter().filter(|r| by_any.contains(&r.row.row)).count() as u64;
            Score::of(play, of).with_parts(vec![part("earned with shortcuts", any)])
        },
        rows.iter().map(|r| r.file.clone()),
    );
    let mut notes = vec![
        "Slides in the data: the rows of the layer's data/endgame.txt (contracts 11.18), \
         by the content file of the slide's line (a video, which has none, by the base \
         master). Earned: the row's global held its value at a probe."
            .to_owned(),
    ];
    notes.extend(evidence_note(&runs));
    Dimension {
        number: 3,
        key: "endings",
        title: "Endings",
        status: if runs_given {
            if runs.iter().any(|r| r.source == "evidence.json") {
                Status::Partial
            } else {
                Status::Measured
            }
        } else {
            Status::NotMeasured
        },
        measure: "ending slides a played run earned, of the slides in the data".to_owned(),
        rows: table,
        notes,
    }
}

/// The content file a scenario belongs to: the last in load order of the
/// files its references name, else the base master.
fn scenario_file(s: &ScenarioInfo, files: &[String]) -> String {
    files
        .iter()
        .rev()
        .find(|f| s.files.contains(*f))
        .or(files.first())
        .cloned()
        .unwrap_or_default()
}

/// Dimension 4, Shortcut burn-down: shortcuts left in the scenarios, by kind.
pub fn shortcuts(files: &[String], game: &str, scenarios: &[ScenarioInfo]) -> Dimension {
    let short = short_of(game);
    let mine: Vec<&ScenarioInfo> = scenarios
        .iter()
        .filter(|s| s.game.as_deref() == short)
        .collect();
    let setup: Vec<&&ScenarioInfo> = mine.iter().filter(|s| !s.played).collect();
    let rows = per_file(
        files,
        "shortcut steps",
        |file| {
            let these: Vec<&&&ScenarioInfo> = setup
                .iter()
                .filter(|s| in_file(file, &scenario_file(s, files)))
                .collect();
            let steps: u64 = these.iter().map(|s| s.kinds.len() as u64).sum();
            let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
            for s in &these {
                for k in &s.kinds {
                    if scenario::is_shortcut(k) {
                        *kinds.entry(k.as_str()).or_default() += 1;
                    }
                }
            }
            let total: u64 = kinds.values().sum();
            let mut by: Vec<(&str, u64)> = kinds.into_iter().collect();
            by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            let mut parts = vec![part("scenario files", these.len() as u64)];
            parts.extend(by.into_iter().map(|(k, n)| part(k, n)));
            Score::of(total, steps).with_parts(parts)
        },
        setup.iter().map(|s| scenario_file(s, files)),
    );
    let played: Vec<&&ScenarioInfo> = mine.iter().filter(|s| s.played).collect();
    Dimension {
        number: 4,
        key: "shortcut_burn_down",
        title: "Shortcut burn-down",
        status: Status::Measured,
        measure: format!(
            "shortcut steps ({}) in the game's scenario files that allow them, of all their \
             steps (assertions included); the goal is 0",
            scenario::SHORTCUTS.join(", ")
        ),
        rows,
        notes: vec![
            format!(
                "Counted: every scenario file of the game (its `game`, else its file name's \
                 prefix) without `\"no_shortcuts\": true`. Left out, the played runs: {} \
                 ({} steps, 0 shortcuts by the loader's rule).",
                if played.is_empty() {
                    "none".to_owned()
                } else {
                    played
                        .iter()
                        .map(|s| format!("`{}`", s.file))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                played.iter().map(|s| s.kinds.len()).sum::<usize>()
            ),
            "A scenario belongs to the last content file in load order that its references \
             name, else to the base master."
                .to_owned(),
        ],
    }
}

/// Dimension 5, Lowering coverage: compiled / (compiled + fallback + dropped) per
/// section, barks included.
pub fn lowering(sim: &SimSummary) -> Dimension {
    if sim.sections.is_empty() {
        return Dimension {
            number: 5,
            key: "lowering_coverage",
            title: "Lowering coverage",
            status: Status::NotMeasured,
            measure: "compiled, of compiled + fallback + dropped, per section".to_owned(),
            rows: vec![Row::new(
                ALL,
                "lowering",
                Score::not_measured("sim-report.md has no lowering table"),
            )],
            notes: Vec::new(),
        };
    }
    let mut rows = Vec::new();
    let (mut value, mut of) = (0, 0);
    for s in &sim.sections {
        value += s.compiled;
        of += s.compiled + s.fallback + s.dropped;
        rows.push(Row::new(
            ALL,
            &s.name,
            Score::of(s.compiled, s.compiled + s.fallback + s.dropped).with_parts(vec![
                part("fallback", s.fallback),
                part("dropped", s.dropped),
                part("folded (not counted)", s.folded),
            ]),
        ));
    }
    let mut parts = Vec::new();
    if let Some(n) = sim.reason("dialogue", "bark") {
        parts.push(part("bark lines not lowered (in dialogue's dropped)", n));
    }
    if let Some(n) = sim.build_errors {
        parts.push(part("build errors", n));
    }
    rows.insert(
        0,
        Row::new(ALL, "every section", Score::of(value, of).with_parts(parts)),
    );
    Dimension {
        number: 5,
        key: "lowering_coverage",
        title: "Lowering coverage",
        status: Status::Measured,
        measure: "compiled, of compiled + fallback + dropped, per section of the lowering \
                  (sim-report.md); a bark line not lowered is dropped, so barks count"
            .to_owned(),
        rows,
        notes: vec![
            "The sim report counts the whole layer; it is not split by content file yet."
                .to_owned(),
        ],
    }
}

/// The source's topic types (`DIAL` `DATA`), for the INFO counts.
fn topic_type(kind: i64) -> &'static str {
    match kind {
        0 => "topic",
        1 => "conversation",
        2 => "combat",
        3 => "persuasion",
        4 => "detection",
        5 => "service",
        6 => "miscellaneous",
        7 => "radio",
        _ => "no topic",
    }
}

/// Dimension 6, Dialogue and barks.
pub fn dialogue(mir: &MirFacts, sim: &SimSummary) -> Dimension {
    let mut rows = Vec::new();
    if let Some(d) = sim.sections.iter().find(|s| s.name == "dialogue") {
        let mut parts = Vec::new();
        if let Some(n) = sim.reason("dialogue", "bark") {
            parts.push(part("bark lines not lowered", n));
        }
        if let Some(n) = sim.reason("dialogue", "topic nothing leads to") {
            parts.push(part("lines of a topic nothing leads to", n));
        }
        parts.push(part("folded away for a speaker (not counted)", d.folded));
        rows.push(Row::new(
            ALL,
            "dialogue lines lowered (per speaker)",
            Score::of(d.compiled, d.compiled + d.dropped + d.fallback).with_parts(parts),
        ));
    }
    rows.extend(per_file(
        &mir.files,
        "source INFOs (reachable and lowered: not measured yet)",
        |file| {
            let mut by: BTreeMap<&str, u64> = BTreeMap::new();
            for (f, kinds) in &mir.infos {
                if in_file(file, f) {
                    for (k, n) in kinds {
                        *by.entry(topic_type(*k)).or_default() += n;
                    }
                }
            }
            let of = by.values().sum();
            Score::not_measured(
                "the sim report counts lowered lines per speaker, not per source INFO",
            )
            .with_of(of)
            .with_parts(by.into_iter().map(|(k, n)| part(k, n)).collect())
        },
        mir.infos.keys().cloned(),
    ));
    Dimension {
        number: 6,
        key: "dialogue_and_barks",
        title: "Dialogue and barks",
        status: Status::Partial,
        measure: "dialogue lines lowered per speaker (sim-report.md); INFOs and barks \
                  reachable and lowered of those the source can show: not measured yet"
            .to_owned(),
        rows,
        notes: vec![
            "Not measured yet: INFOs reachable in play and lowered, per source INFO. The \
             lowering counts each line once per speaker that can say it and does not record \
             which source INFOs it reached; a per-INFO count needs a sim report line \
             (proposed to the transpiler's owner)."
                .to_owned(),
        ],
    }
}

/// Dimension 7, Voice.
pub fn voice(
    mir: &MirFacts,
    voiced: u64,
    lines: u64,
    world_voice: Option<&WorldVoiceIndex>,
    sound_keys: &BTreeSet<String>,
) -> Dimension {
    let Some(idx) = world_voice else {
        let mut rows = vec![Row::new(
            ALL,
            "dialogue lines the layer voices",
            Score {
                value: Some(voiced),
                note: Some(
                    "lines with a voice file in the source: not measured yet (the voice archives \
                     are the install's, not the world's; P8.1 maps them)"
                        .to_owned(),
                ),
                parts: vec![part("dialogue message lines in the layer", lines)],
                ..Score::default()
            },
        )];
        rows.extend(per_file(
            &mir.files,
            "source response lines (voiced or not)",
            |file| {
                let of = mir
                    .responses
                    .iter()
                    .filter(|(f, _)| in_file(file, f))
                    .map(|(_, n)| *n)
                    .sum();
                Score::not_measured("which of them have a voice file is the install's to say")
                    .with_of(of)
            },
            mir.responses.keys().cloned(),
        ));
        return Dimension {
            number: 7,
            key: "voice",
            title: "Voice",
            status: Status::NotMeasured,
            measure: "response lines with a voice file that the layer plays, of the lines that \
                      have one in the source"
                .to_owned(),
            rows,
            notes: vec![
                "Not measured yet: the denominator needs the install's voice archives (P8.1); \
                 the numerator is the layer's dialogue lines with a sound field."
                    .to_owned(),
            ],
        };
    };

    let mut played_by_file: BTreeMap<String, u64> = BTreeMap::new();
    let mut entries_by_file: BTreeMap<String, u64> = BTreeMap::new();
    for entry in &idx.responses {
        let plugin = super::sources::file_of(&entry.info).unwrap_or_else(|| {
            entry
                .info
                .split_once(':')
                .map(|(p, _)| p.to_ascii_lowercase())
                .unwrap_or_default()
        });
        *entries_by_file.entry(plugin.clone()).or_default() += 1;
        let is_played = (!entry.default_sound.is_empty()
            && sound_keys.contains(&entry.default_sound.to_ascii_lowercase()))
            || entry
                .by_voice_type
                .values()
                .any(|k| !k.is_empty() && sound_keys.contains(&k.to_ascii_lowercase()));
        if is_played {
            *played_by_file.entry(plugin).or_default() += 1;
        }
    }

    let plugins_lower: BTreeMap<String, (u64, u64)> = {
        let mut map: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for (p, counts) in &idx.plugins {
            let slot = map.entry(p.to_ascii_lowercase()).or_default();
            slot.0 += counts.total_responses;
            slot.1 += counts.voiced_responses;
        }
        map
    };

    let extra: BTreeSet<String> = plugins_lower
        .keys()
        .chain(entries_by_file.keys())
        .cloned()
        .collect();

    let rows = per_file(
        &mir.files,
        "voiced source response lines the layer plays",
        |file| {
            let (total, voiced_from_plugins): (u64, u64) = plugins_lower
                .iter()
                .filter(|(p, _)| in_file(file, p))
                .fold((0, 0), |acc, (_, &(t, v))| (acc.0 + t, acc.1 + v));
            let entries: u64 = entries_by_file
                .iter()
                .filter(|(p, _)| in_file(file, p))
                .map(|(_, &n)| n)
                .sum();
            let of = if plugins_lower.is_empty() {
                entries
            } else {
                voiced_from_plugins
            };
            let total = if plugins_lower.is_empty() {
                mir.responses
                    .iter()
                    .filter(|(f, _)| in_file(file, f))
                    .map(|(_, &n)| n)
                    .sum::<u64>()
                    .max(of)
            } else {
                total
            };
            let played: u64 = played_by_file
                .iter()
                .filter(|(p, _)| in_file(file, p))
                .map(|(_, &n)| n)
                .sum::<u64>()
                .min(of);
            let mut parts = vec![
                part("source response lines", total),
                part(
                    "without a voice file in the source",
                    total.saturating_sub(of),
                ),
            ];
            if file.is_none() {
                parts.push(part("dialogue message lines voiced in the layer", voiced));
                parts.push(part("dialogue message lines in the layer", lines));
                parts.push(part(
                    "voice sound keys in the layer",
                    sound_keys.len() as u64,
                ));
            }
            Score::of(played, of).with_parts(parts)
        },
        extra,
    );

    Dimension {
        number: 7,
        key: "voice",
        title: "Voice",
        status: Status::Measured,
        measure: "response lines with a voice file that the layer plays, of the lines that \
                  have one in the source (world-voice.json)"
            .to_owned(),
        rows,
        notes: vec![
            "Source denominator: world-voice.json (P8.1), counting response lines in the MIR \
             that match a voice file in the install's archives. A voiced source response counts \
             as played when the layer references its engine sound key (default or speaker voice \
             type) in text/english/dialog/*.msg or a scripts/*.int string literal (mod_speak)."
                .to_owned(),
        ],
    }
}

/// Dimension 8, Reachability, from the classes of [`super::reach`].
pub fn reachability(
    files: &[String],
    classed: &[(String, &'static str)],
    note: Option<String>,
) -> Dimension {
    let rows = per_file(
        files,
        "gameplay placements reached from an entrance",
        |file| {
            let mine: Vec<&(String, &str)> = classed
                .iter()
                .filter(|(r, _)| in_file(file, &super::sources::file_of(r).unwrap_or_default()))
                .collect();
            let of = mine.len() as u64;
            let reached = mine.iter().filter(|c| c.1 == super::reach::REACHED).count() as u64;
            let parts = super::reach::CLASSES
                .iter()
                .skip(1)
                .map(|class| part(*class, mine.iter().filter(|c| c.1 == *class).count() as u64))
                .filter(|p| p.count > 0)
                .collect();
            Score::of(reached, of).with_parts(parts)
        },
        classed
            .iter()
            .filter_map(|(r, _)| super::sources::file_of(r)),
    );
    Dimension {
        number: 8,
        key: "reachability",
        title: "Reachability",
        status: if note.is_some() {
            Status::NotMeasured
        } else {
            Status::Measured
        },
        measure: "gameplay placements (the map stage's level-assignment references) whose \
                  component a walker reaches from the map's entrance, of all of them"
            .to_owned(),
        rows,
        notes: note.into_iter().collect(),
    }
}

/// Dimension 9, Combat staging: `fight` steps against `kill` stand-ins.
pub fn combat(
    files: &[String],
    game: &str,
    scenarios: &[ScenarioInfo],
    runs: &[RunSeen],
) -> Dimension {
    let short = short_of(game);
    let mine: Vec<&ScenarioInfo> = scenarios
        .iter()
        .filter(|s| s.game.as_deref() == short)
        .collect();
    let runs = runs_of(runs, game);
    let rows = per_file(
        files,
        "fights run by `fight`",
        |file| {
            let these: Vec<&&ScenarioInfo> = mine
                .iter()
                .filter(|s| in_file(file, &scenario_file(s, files)))
                .collect();
            let count = |kind: &str| -> u64 {
                these
                    .iter()
                    .map(|s| s.kinds.iter().filter(|k| *k == kind).count() as u64)
                    .sum()
            };
            let (fight, kill) = (count("fight"), count("kill"));
            Score::of(fight, fight + kill).with_parts(vec![part("kill", kill)])
        },
        mine.iter().map(|s| scenario_file(s, files)),
    );
    let mut results: BTreeMap<&str, u64> = BTreeMap::new();
    for r in &runs {
        for f in &r.fights {
            *results.entry(f.as_str()).or_default() += 1;
        }
    }
    let mut notes =
        vec!["Counted over every scenario file of the game, played runs included.".to_owned()];
    if !results.is_empty() {
        notes.push(format!(
            "Fight results in the runs given: {}.",
            results
                .iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Dimension {
        number: 9,
        key: "combat_staging",
        title: "Combat staging",
        status: Status::Measured,
        measure: "`fight` steps, of `fight` and `kill` steps (a kill stands in for a fight)"
            .to_owned(),
        rows,
        notes,
    }
}

/// Dimension 10, Stability: autoplay bot hours without a crash or a stuck loop.
pub fn stability(bundles: &Bundles) -> Dimension {
    Dimension {
        number: 10,
        key: "stability",
        title: "Stability",
        status: Status::NotMeasured,
        measure: "autoplay bot hours without a crash or a stuck loop (B2.6)".to_owned(),
        rows: vec![Row::new(
            ALL,
            "bot soak hours",
            Score::not_measured("no soak log yet (P11.1)").with_parts(vec![
                part(
                    "engine-check bundles (load checks, not a soak)",
                    bundles.runs,
                ),
                part("their ticks", bundles.ticks),
                part("not clean", bundles.not_clean.len() as u64),
            ]),
        )],
        notes: if bundles.not_clean.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "Bundles not clean: {}.",
                bundles.not_clean.join(", ")
            )]
        },
    }
}

/// Dimension 11, Load budget: each program's estimated steps against its budget.
pub fn load_budget(sizes: &[ProgramSize], programs: Option<u64>) -> Dimension {
    let mut ranked: Vec<&ProgramSize> = sizes.iter().collect();
    ranked.sort_by(|a, b| {
        let ra = a.instructions as f64 / a.budget() as f64;
        let rb = b.instructions as f64 / b.budget() as f64;
        rb.total_cmp(&ra).then(a.file.cmp(&b.file))
    });
    let half = sizes
        .iter()
        .filter(|s| s.instructions * 2 <= s.budget())
        .count() as u64;
    let mut parts: Vec<Part> = ranked
        .iter()
        .take(5)
        .map(|s| {
            part(
                format!(
                    "{}: budget {}, largest procedure `{}` {} instructions; instructions",
                    s.file,
                    s.budget(),
                    s.largest.0,
                    s.largest.1
                ),
                s.instructions,
            )
        })
        .collect();
    if let Some(p) = sizes.iter().map(|s| s.largest.1).max() {
        parts.insert(0, part("largest procedure of any program, instructions", p));
    }
    let mut notes = vec![
        "Steps are estimated at one per instruction, a real script's rate (SPEC-017 8.2); \
         the engine's stack model counts merges that re-explore loops as more. The \
         engine's load check is the measure, this the warning sign."
            .to_owned(),
    ];
    if let Some(n) = programs
        && n != sizes.len() as u64
    {
        notes.push(format!(
            "The sim report lists {n} programs; {} were read from scripts/.",
            sizes.len()
        ));
    }
    Dimension {
        number: 11,
        key: "load_budget",
        title: "Load budget",
        status: if sizes.is_empty() {
            Status::NotMeasured
        } else {
            Status::Measured
        },
        measure: "programs whose estimated steps stay within half their load-time step budget \
                  ((16 x instructions) clamped to 250,000..1,000,000), of all programs"
            .to_owned(),
        rows: vec![Row::new(
            ALL,
            "programs within half their budget",
            Score::of(half, sizes.len() as u64).with_parts(parts),
        )],
        notes,
    }
}
