//! `mojave-convert audit-story`: a whole-master audit of the storyline
//! against what the transpiler can lower.
//!
//! One pass over the game's master plugin ([`load`]) reads every quest,
//! script, dialogue topic and INFO, terminal, note, message, global,
//! faction, NPC, creature, cell, worldspace and placed reference. Every
//! script (records and embedded result scripts) is compiled by the
//! transpiler's front end, every condition term lowered by its condition
//! lowering, and every call classified by `transpile::audit` ([`analyze`]).
//! [`world`] adds the creature skeletons, worldspaces, interior clusters
//! and engine-limit totals; [`report`] writes `storyline-audit.md` and
//! `storyline-audit.json` into the output directory.
//!
//! Read-only on the install; no Fallout 2 install is needed. The output
//! holds no path, time or host name, and is byte-identical across runs
//! and `--jobs` values.

pub mod analyze;
pub mod cosmetic;
pub mod load;
pub mod model;
pub mod report;
pub mod world;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mir::GameVariant;
use transpile::audit::{Auditor, Class};

use crate::config::ConvertError;
use crate::source::{self, Install};

pub use model::Audit;

/// The markdown summary's file name.
pub const MARKDOWN: &str = "storyline-audit.md";
/// The JSON document's file name.
pub const JSON: &str = "storyline-audit.json";

/// What a run wrote.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The audit.
    pub audit: Audit,
    /// The game.
    pub game: GameVariant,
    /// `<out>/storyline-audit.md`.
    pub markdown: PathBuf,
    /// `<out>/storyline-audit.json`.
    pub json: PathBuf,
    /// Wall-clock time of each step. Not written anywhere.
    pub timings: Vec<(String, Duration)>,
}

/// The method lines of the report header.
fn method() -> Vec<String> {
    [
        "Scope: the game's master plugin alone, every record of it. Scripts are every SCPT \
         record and every embedded result script (quest stages, dialogue INFOs, terminal \
         items, package events); conditions are every CTDA of quests, stage entries, \
         objective targets, INFOs, terminal items, packages and message buttons.",
        "Each script is compiled by the transpiler's own front end (lexer, parser, name \
         resolution against every editor id of the plugin). Each condition term is lowered \
         alone by its condition lowering.",
        "Calls the front end keeps are classified by the real lowering, by capability: the \
         call's arguments are mapped to stand-ins of the same record type in a small \
         synthetic module (a quest with stages, objectives and variables, an actor with an \
         object script, a placed reference of each kind, items, a note, a terminal, a \
         message, a global, a leveled list, a cell and its worldspace), the call is put in \
         the stand-in's object script (or, for quest scripts and stage scripts, the quest \
         script) as a statement or as a value, as at its call site, and the module is lowered \
         by transpile::lower_layer twice: with no facts (no placement index, no PIDs, no map \
         cells, as a whole-game lowering without built maps would run) and with every fact \
         the stand-ins have. The lowering's own counts (compiled, folded, dropped, fallback) \
         against the same module without the call give the class.",
        "Whole-game lowering has no built maps, so a lowering that needs map facts is \
         reported as supported given facts, apart from unconditional support, never as a \
         failure.",
        "A quest's scope: its quest script, its stage result scripts and the INFOs whose QSTI \
         names it (their result scripts and conditions), plus its own, stage-entry and \
         objective-target conditions. References: forms its code and conditions name, its \
         objective targets and its INFOs' speakers; placed references count as their base \
         (characters, items) and their cell and worldspace (locations).",
        "Statements that do not parse and bare names that resolve to nothing are not \
         counted as calls; their totals are given below.",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(std::iter::once(cosmetic::rule()))
    .collect()
}

/// Audits one plugin's bytes.
///
/// # Errors
///
/// When the plugin does not parse, or the probe module does not build.
pub fn audit_plugin(
    bytes: &[u8],
    plugin_name: &str,
    game: GameVariant,
    jobs: usize,
) -> Result<(Audit, Vec<(String, Duration)>), String> {
    let mut timings = Vec::new();
    let mut clock = Instant::now();
    let mut lap = |timings: &mut Vec<(String, Duration)>, step: &str| {
        timings.push((step.to_owned(), clock.elapsed()));
        clock = Instant::now();
    };
    let loaded = load::load(bytes, plugin_name, jobs)?;
    lap(&mut timings, "read and decode the plugin");
    let source = analyze::sim_source(&loaded, game.id());
    let names = source.name_table();
    drop(source);
    lap(&mut timings, "name table");
    let stages: BTreeSet<i16> = loaded
        .quests
        .values()
        .flat_map(|q| q.stages.iter().map(|s| s.index))
        .collect();
    let objectives: BTreeSet<i32> = loaded
        .quests
        .values()
        .flat_map(|q| q.objectives.iter().map(|o| o.index))
        .collect();
    let auditor =
        Auditor::new(&stages, &objectives).map_err(|e| format!("the lowering probe: {e}"))?;
    let analysis = analyze::analyze(&loaded, &names, &auditor, jobs);
    lap(&mut timings, "compile, lower and classify");
    let places = analyze::Places::new(&loaded);
    let quests = analyze::quests(&loaded, &analysis, &places);
    let owners = analyze::quest_owners(&analysis, &loaded);
    let scripts = analyze::usage(&analysis, analyze::Kind::Script, &owners);
    let conditions = analyze::usage(&analysis, analyze::Kind::Condition, &owners);
    let cosmetic_noop = analyze::cosmetic_noop(&analysis, &scripts);
    lap(&mut timings, "per-quest and whole-game tallies");
    let characters = analyze::quest_characters(&quests, &loaded);
    let creature_skeletons = world::skeletons(&loaded, &characters);
    let (worldspaces, interiors) = world::places(&loaded, &places);
    let engine_limits = world::limits(&loaded, &analysis, &quests, &worldspaces, &interiors);
    lap(&mut timings, "skeletons, worldspaces, clusters, limits");
    let audit = Audit {
        schema: model::SCHEMA,
        game: game.id().to_owned(),
        plugin: loaded.plugin.clone(),
        classes: Class::ALL
            .iter()
            .map(|c| model::ClassDefinition {
                name: c.name().to_owned(),
                definition: c.definition().to_owned(),
            })
            .collect(),
        method: method(),
        records: loaded.counts.clone(),
        front_end: analysis.front.clone(),
        scripts,
        conditions,
        cosmetic_noop,
        quests,
        creature_skeletons,
        worldspaces,
        interiors,
        engine_limits,
    };
    Ok((audit, timings))
}

/// A file of `dir` by name, ignoring ASCII case.
pub(crate) fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// Runs the audit on an install and writes the two files into `out`.
///
/// # Errors
///
/// When the install does not resolve, its master cannot be read or
/// parsed, or the files cannot be written.
pub fn run(install: &Install, out: &Path, jobs: usize) -> Result<Outcome, ConvertError> {
    let resolved = source::resolve(install, None)?;
    let master = resolved.game.master_name();
    let path = find_file(&resolved.data_dir, master).ok_or_else(|| ConvertError::Source {
        flag: install.flag,
        game: Some(resolved.game),
        path: install.dir.clone(),
        reason: format!("no {master} in the data directory"),
    })?;
    let started = Instant::now();
    let bytes = std::fs::read(&path).map_err(|source| ConvertError::Io {
        path: path.clone(),
        source,
    })?;
    let read = started.elapsed();
    let (audit, mut timings) = audit_plugin(&bytes, master, resolved.game, jobs)
        .map_err(|e| ConvertError::stage("audit-story", e))?;
    timings.insert(0, ("read the master file".to_owned(), read));
    let clock = Instant::now();
    std::fs::create_dir_all(out).map_err(|source| ConvertError::Io {
        path: out.to_owned(),
        source,
    })?;
    let markdown = out.join(MARKDOWN);
    let json = out.join(JSON);
    for (file, text) in [
        (
            &markdown,
            report::markdown(&audit, resolved.game.display_name()),
        ),
        (&json, report::json(&audit)),
    ] {
        std::fs::write(file, text).map_err(|source| ConvertError::Io {
            path: file.clone(),
            source,
        })?;
    }
    timings.push(("write the report".to_owned(), clock.elapsed()));
    Ok(Outcome {
        audit,
        game: resolved.game,
        markdown,
        json,
        timings,
    })
}

/// The console lines of a run.
pub fn console_lines(outcome: &Outcome) -> Vec<String> {
    let a = &outcome.audit;
    let pct = |usage: &model::Usage, class: &str| {
        let n = usage.by_class.get(class).copied().unwrap_or(0);
        if usage.calls == 0 {
            0.0
        } else {
            n as f64 * 100.0 / usage.calls as f64
        }
    };
    let mut lines = vec![format!(
        "{}: {} quests, {} stages, {} objectives",
        outcome.game.display_name(),
        a.engine_limits.quests,
        a.engine_limits.quest_stages,
        a.engine_limits.quest_objectives
    )];
    for (label, usage) in [
        ("script calls", &a.scripts),
        ("condition terms", &a.conditions),
    ] {
        lines.push(format!(
            "{label}: {} (supported {:.1}%, given facts {:.1}%, fallback {:.1}%, dropped {:.1}%, unknown {:.1}%)",
            usage.calls,
            pct(usage, "supported"),
            pct(usage, "supported_given_facts"),
            pct(usage, "fallback"),
            pct(usage, "dropped"),
            pct(usage, "unknown"),
        ));
    }
    if let Some(g) = &a.scripts.gameplay {
        lines.push(format!(
            "script calls, gameplay-effective: {} after {} {} calls (supported {:.1}%, \
             supported + given facts {:.1}%, fallback/dropped/unknown {:.1}%)",
            g.calls,
            g.cosmetic_noop,
            cosmetic::NAME,
            g.shares.supported_pct,
            g.shares.supported_or_given_facts_pct,
            g.shares.blocker_pct,
        ));
    }
    lines.push(format!("report: {}", outcome.markdown.display()));
    lines.push(format!("json: {}", outcome.json.display()));
    lines
}
