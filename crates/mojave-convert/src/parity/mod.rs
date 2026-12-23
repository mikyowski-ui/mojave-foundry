//! `mojave-convert parity <world>` (parity plan §3, P0.1): the parity
//! scoreboard of a built world, written as `parity-report.md` and
//! `parity.json` beside its `sim-report.md`.
//!
//! Eleven dimensions, each counted per content file (the base master and
//! each DLC, by the form keys' file) and for `all` of them; a count the
//! world cannot give per file (the sim report's) is given for `all` only.
//! What is read:
//! - the world's MIR (`mir/`: the content files, quests, stages,
//!   objectives, INFOs and responses), `sim-report.md`, `map-report.md`,
//!   `map-placements.json`, the layer's maps, programs, `endgame.txt` and
//!   dialogue messages, and `engine-check/`;
//! - the scenario files (`--scenarios`, `scripts/story` by default);
//! - the evidence of story runs (`--runs`): each run's `stages.json`
//!   (P0.2), or for an older run its `evidence.json` and the build's
//!   `story-index.json`.
//!
//! A dimension whose data does not exist yet is "not measured yet", with
//! the reason. No number is guessed, and no quest, map or form id is named
//! in code: the main quests come from a `--main-quests` list, or
//! provisionally from the data's next-quest links.

pub mod load;
pub mod reach;
pub mod score;
pub mod sources;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::story::evidence::parse_endgame;

/// The report files.
pub const REPORT_MD: &str = "parity-report.md";
pub const REPORT_JSON: &str = "parity.json";
/// `parity.json`'s schema.
pub const SCHEMA: u32 = 1;
/// The row key of a count over every content file (or the whole layer).
pub const ALL: &str = "all";

/// A dimension's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Measured,
    /// Measured in part; the notes say what is missing.
    Partial,
    NotMeasured,
}

impl Status {
    pub fn words(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Partial => "partly measured",
            Self::NotMeasured => "not measured yet",
        }
    }
}

/// One named count of a breakdown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Part {
    pub name: String,
    pub count: u64,
}

/// A count: `value` of `of`; either is `None` when not measured, and then
/// `note` says why.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Score {
    pub value: Option<u64>,
    pub of: Option<u64>,
    pub percent: Option<f64>,
    pub parts: Vec<Part>,
    pub note: Option<String>,
}

impl Score {
    /// `value` of `of`, with its percentage (to 0.1) when `of` is not 0.
    pub fn of(value: u64, of: u64) -> Self {
        Self {
            value: Some(value),
            of: Some(of),
            percent: (of > 0).then(|| (value as f64 * 1000.0 / of as f64).round() / 10.0),
            ..Self::default()
        }
    }
    pub fn not_measured(why: &str) -> Self {
        Self {
            note: Some(why.to_owned()),
            ..Self::default()
        }
    }
    pub fn with_of(mut self, of: u64) -> Self {
        self.of = Some(of);
        self
    }
    pub fn with_parts(mut self, parts: Vec<Part>) -> Self {
        self.parts = parts;
        self
    }
    /// `12 of 40 (30.0 %)`, or what is known.
    pub fn words(&self) -> String {
        match (self.value, self.of) {
            (Some(v), Some(o)) => match self.percent {
                Some(p) => format!("{} of {} ({p:.1} %)", thousands(v), thousands(o)),
                None => format!("{} of {}", thousands(v), thousands(o)),
            },
            (Some(v), None) => format!("{} of (not measured yet)", thousands(v)),
            (None, Some(o)) => format!("not measured yet, of {}", thousands(o)),
            (None, None) => "not measured yet".to_owned(),
        }
    }
}

/// One row of a dimension: a content file (or `all`) and what is counted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub file: String,
    pub what: String,
    pub score: Score,
}

impl Row {
    pub fn new(file: &str, what: &str, score: Score) -> Self {
        Self {
            file: file.to_owned(),
            what: what.to_owned(),
            score,
        }
    }
}

/// One dimension of plan §3.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dimension {
    pub number: u8,
    pub key: &'static str,
    pub title: &'static str,
    pub status: Status,
    /// What the count is.
    pub measure: String,
    pub rows: Vec<Row>,
    pub notes: Vec<String>,
}

/// The scoreboard of one world.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub schema: u32,
    /// The world directory's name.
    pub world: String,
    /// The game id (`falloutnv`, `fallout3`).
    pub game: String,
    /// The content files, in load order.
    pub content_files: Vec<String>,
    /// What was read, one line each.
    pub sources: Vec<String>,
    pub dimensions: Vec<Dimension>,
}

/// What `parity` is asked.
#[derive(Debug, Clone, Default)]
pub struct ParityOptions {
    /// The world (a `--out` of `world` or `install`).
    pub world: PathBuf,
    /// The scenario files' directory.
    pub scenarios: PathBuf,
    /// Directories holding story-run evidence.
    pub runs: Vec<PathBuf>,
    /// A main-quest list (TOML).
    pub main_quests: Option<PathBuf>,
    /// Where the report goes (the world directory when `None`).
    pub out: Option<PathBuf>,
    /// Skip the walk of the written maps (dimension 8 reads as not
    /// measured).
    pub no_walk: bool,
}

/// A number with thousands separators.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The layer folder of a world (`mods/mojave`).
fn layer_of(world: &Path) -> PathBuf {
    world.join("mods").join("mojave")
}

/// Each gameplay placement's reference and dimension-8 class.
type Classed = Vec<(String, &'static str)>;

/// Dimension 8's classes: each gameplay placement's reference and class,
/// and how many hidden placements stand in a reached region; or why the
/// walk could not be made.
fn reach_classes(world: &Path) -> Result<(Classed, usize), String> {
    let span = crate::timings::span("parity: placements");
    let report = sources::read_text(&world.join("map-report.md"))?;
    let lines = reach::level_assignments(&report);
    let index = crate::placements::read(world)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no map-placements.json".to_owned())?;
    let mut placements = Vec::new();
    for (map, reference) in &lines {
        let placed = index
            .placed
            .iter()
            .filter(|p| p.reference.as_deref() == Some(reference.as_str()))
            .find(|p| &p.map == map)
            .or_else(|| {
                index
                    .placed
                    .iter()
                    .find(|p| p.reference.as_deref() == Some(reference.as_str()))
            });
        placements.push(reach::Placement {
            reference: reference.clone(),
            map: placed.map_or_else(|| map.clone(), |p| p.map.clone()),
            at: placed.map(|p| (usize::from(p.elevation), p.hex)),
            hidden: placed.is_some_and(|p| p.hidden),
        });
    }
    drop(span);
    let span = crate::timings::span("parity: read maps");
    let maps = reach::read_maps(&layer_of(world), None)?;
    drop(span);
    let _span = crate::timings::span("parity: walk");
    let classes = reach::classify_all(&maps, &placements);
    let hidden_reached = placements
        .iter()
        .zip(&classes)
        .filter(|(p, c)| p.hidden && **c == reach::REACHED)
        .count();
    let classed = placements
        .into_iter()
        .map(|p| p.reference)
        .zip(classes)
        .collect();
    Ok((classed, hidden_reached))
}

/// Builds the scoreboard of a world.
pub fn build(options: &ParityOptions) -> Result<Report, String> {
    let world = &options.world;
    let layer = layer_of(world);
    let mut read = Vec::new();
    let span = crate::timings::span("parity: mir");
    let mir = sources::read_mir(&world.join("mir"))?;
    drop(span);
    read.push(format!(
        "mir/: {} content file(s), {} quests",
        mir.files.len(),
        mir.quests.len()
    ));
    let sim_text = sources::read_text(&world.join(crate::sim::REPORT_FILE))?;
    let sim = sources::parse_sim_report(&sim_text);
    read.push(format!(
        "{}: {} sections",
        crate::sim::REPORT_FILE,
        sim.sections.len()
    ));
    let scenarios = sources::read_scenarios(&options.scenarios)?;
    read.push(format!(
        "{}: {} scenario files",
        options.scenarios.display(),
        scenarios.len()
    ));
    let main_list = options
        .main_quests
        .as_deref()
        .map(sources::read_main_quests)
        .transpose()?;
    if let Some(path) = &options.main_quests {
        read.push(format!("main quests: {}", path.display()));
    }
    // Ending rows, each with the content file of its line.
    let endgame = sources::read_latin1(&layer.join("data").join("endgame.txt"))
        .map(|t| parse_endgame(&t))
        .unwrap_or_default();
    let slide_files: Vec<Option<String>> =
        std::fs::read_to_string(world.join("cache").join("sim").join("endgame-slides.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("slides").and_then(|s| s.as_array()).cloned())
            .map(|slides| {
                slides
                    .iter()
                    .map(|s| {
                        s.get("info")
                            .and_then(|i| i.as_str())
                            .and_then(sources::file_of)
                    })
                    .collect()
            })
            .unwrap_or_default();
    let base = mir.files.first().cloned().unwrap_or_default();
    let ending_rows: Vec<score::EndingRow> = endgame
        .iter()
        .map(|row| score::EndingRow {
            row: row.clone(),
            file: slide_files
                .get(row.row - 1)
                .cloned()
                .flatten()
                .unwrap_or_else(|| base.clone()),
        })
        .collect();
    read.push(format!("data/endgame.txt: {} slides", endgame.len()));
    // Runs.
    let span = crate::timings::span("parity: runs");
    let mut runs = Vec::new();
    for root in &options.runs {
        let dirs = sources::find_evidence(root);
        let before = runs.len();
        for dir in dirs {
            runs.push(sources::read_run(&dir, &scenarios, &endgame)?);
        }
        read.push(format!(
            "runs: {} ({} evidence directories)",
            root.display(),
            runs.len() - before
        ));
    }
    drop(span);
    let runs_given = !options.runs.is_empty();
    let world_voice = crate::world::voice::read_world_voice_index(world)
        .filter(|v| v.schema_version == crate::world::voice::WORLD_VOICE_SCHEMA_VERSION);
    if let Some(idx) = &world_voice {
        read.push(format!(
            "{}: {} voiced source responses",
            crate::world::voice::WORLD_VOICE_FILE,
            idx.responses.len()
        ));
    }
    // The layer.
    let span = crate::timings::span("parity: dialogue messages");
    let (voiced, lines) = sources::voiced_lines(&layer)?;
    let sound_keys = sources::voiced_sound_keys(&layer)?;
    drop(span);
    let span = crate::timings::span("parity: programs");
    let sizes = sources::program_sizes(&layer)?;
    drop(span);
    read.push(format!("scripts/: {} programs", sizes.len()));
    let bundles = sources::engine_checks(world);
    let classes = if options.no_walk {
        Err("the map walk was skipped (--no-walk)".to_owned())
    } else {
        reach_classes(world)
    };
    let (classes, hidden_reached, reach_note) = match classes {
        Ok((c, h)) => (c, Some(h), None),
        Err(e) => (Vec::new(), None, Some(format!("Not measured yet: {e}."))),
    };
    let dimensions = vec![
        score::main_quest(&mir, main_list.as_ref(), &runs, runs_given),
        score::quests_completable(&mir, &scenarios, &runs, runs_given),
        score::endings(&mir.files, &mir.game, &ending_rows, &runs, runs_given),
        score::shortcuts(&mir.files, &mir.game, &scenarios),
        score::lowering(&sim),
        score::dialogue(&mir, &sim),
        score::voice(&mir, voiced, lines, world_voice.as_ref(), &sound_keys),
        {
            let mut d = score::reachability(&mir.files, &classes, reach_note);
            if let Some(h) = hidden_reached {
                d.notes.push(format!(
                    "A hidden placement (initially disabled, enabled by a script) counts as \
                     reached when it stands in a reached region ({h} do), else as hidden; \
                     this is the map review's rule (parity plan section 2)."
                ));
            }
            d
        },
        score::combat(&mir.files, &mir.game, &scenarios, &runs),
        score::stability(&bundles),
        score::load_budget(&sizes, sim.programs),
    ];
    Ok(Report {
        schema: SCHEMA,
        world: world
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        game: mir.game.clone(),
        content_files: mir.files.clone(),
        sources: read,
        dimensions,
    })
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The headline row of a dimension for a file: its first row for that
/// file.
fn headline<'a>(d: &'a Dimension, file: &str) -> Option<&'a Row> {
    d.rows.iter().find(|r| r.file == file)
}

/// `parity-report.md`.
pub fn to_markdown(report: &Report) -> String {
    let mut t = String::new();
    let _ = writeln!(t, "# Parity scoreboard: {}\n", report.world);
    let _ = writeln!(
        t,
        "Game `{}`; content files {}. Written by `mojave-convert parity` (parity plan §3, P0.1). \
         The goal is 99 % on every dimension, for the base game and each DLC (dimension 4: 0 \
         shortcuts).\n",
        report.game,
        report
            .content_files
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(t, "Read:\n");
    for s in &report.sources {
        let _ = writeln!(t, "- {s}");
    }
    let mut files: Vec<String> = report.content_files.clone();
    for d in &report.dimensions {
        for r in &d.rows {
            if r.file != ALL && !files.contains(&r.file) {
                files.push(r.file.clone());
            }
        }
    }
    files.push(ALL.to_owned());
    let _ = writeln!(t, "\n## Summary\n");
    let _ = writeln!(
        t,
        "| # | dimension | status | {} |",
        files
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let _ = writeln!(t, "|---:|---|---|{}", "---|".repeat(files.len()));
    for d in &report.dimensions {
        let cells: Vec<String> = files
            .iter()
            .map(|f| headline(d, f).map_or("-".to_owned(), |r| cell(&r.score.words())))
            .collect();
        let _ = writeln!(
            t,
            "| {} | {} | {} | {} |",
            d.number,
            d.title,
            d.status.words(),
            cells.join(" | ")
        );
    }
    for d in &report.dimensions {
        let _ = writeln!(t, "\n## {}. {}\n", d.number, d.title);
        let _ = writeln!(t, "Status: {}. Counted: {}.\n", d.status.words(), d.measure);
        let _ = writeln!(t, "| file | what | count | breakdown |\n|---|---|---|---|");
        for r in &d.rows {
            let mut words = r.score.words();
            if let Some(note) = &r.score.note {
                words.push_str(&format!(" ({note})"));
            }
            let parts = r
                .score
                .parts
                .iter()
                .map(|p| format!("{} {}", p.name, thousands(p.count)))
                .collect::<Vec<_>>()
                .join("; ");
            let _ = writeln!(
                t,
                "| `{}` | {} | {} | {} |",
                r.file,
                cell(&r.what),
                cell(&words),
                cell(&parts)
            );
        }
        if !d.notes.is_empty() {
            let _ = writeln!(t);
            for n in &d.notes {
                let _ = writeln!(t, "- {n}");
            }
        }
    }
    t
}

/// Builds and writes the scoreboard; the report and where it went.
pub fn run(options: &ParityOptions) -> Result<(Report, PathBuf), String> {
    let report = build(options)?;
    let out = options.out.clone().unwrap_or_else(|| options.world.clone());
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let md = out.join(REPORT_MD);
    std::fs::write(&md, to_markdown(&report)).map_err(|e| format!("{}: {e}", md.display()))?;
    let json = out.join(REPORT_JSON);
    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&json, text).map_err(|e| format!("{}: {e}", json.display()))?;
    Ok((report, out))
}

/// The console lines: one per dimension and file.
pub fn console_lines(report: &Report) -> Vec<String> {
    let mut out = Vec::new();
    for d in &report.dimensions {
        let mut seen = BTreeSet::new();
        for r in &d.rows {
            if !seen.insert(r.file.clone()) {
                continue;
            }
            out.push(format!(
                "{:>2} {:<22} {:<16} {}",
                d.number,
                d.title,
                r.file,
                r.score.words()
            ));
        }
    }
    out
}
