//! What the scoreboard reads: a world's own outputs (`sim-report.md`, the
//! MIR's records, the layer's tables and programs), the scenario files and
//! the evidence of story runs. Each reader turns files into the plain
//! values of [`super::score`], so that the scoring is tested on synthetic
//! values.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::story::evidence::{self, Evidence, StageLog, StageWatch, WatchEnding};
use crate::story::index::{IndexGlobal, IndexQuest};
use crate::story::scenario;

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// A text file read as Latin-1 (the layer's tables are 8-bit).
pub fn read_latin1(path: &Path) -> Result<String, String> {
    std::fs::read(path)
        .map(|b| b.iter().map(|&c| char::from(c)).collect())
        .map_err(io(path))
}

/// A UTF-8 text file (a report), any bad byte replaced.
pub fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(io(path))
}

/// The content file of a form key (`falloutnv.esm:0a1b2c`), lower case.
pub fn file_of(key: &str) -> Option<String> {
    let (file, form) = key.rsplit_once(':')?;
    let lower = file.to_ascii_lowercase();
    (form.len() == 6
        && form.bytes().all(|b| b.is_ascii_hexdigit())
        && (lower.ends_with(".esm") || lower.ends_with(".esp")))
    .then_some(lower)
}

// ---- sim-report.md ---------------------------------------------------------

/// One row of the lowering's sections table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionRow {
    pub name: String,
    pub compiled: u64,
    pub folded: u64,
    pub dropped: u64,
    pub fallback: u64,
}

/// What the scoreboard takes from `sim-report.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimSummary {
    pub programs: Option<u64>,
    pub build_errors: Option<u64>,
    /// `## Sections (the lowering)`.
    pub sections: Vec<SectionRow>,
    /// Per section, its listed reasons: count and text (the report lists
    /// the largest twelve).
    pub reasons: BTreeMap<String, Vec<(u64, String)>>,
}

impl SimSummary {
    /// The count of the first reason of `section` whose text contains
    /// `needle`.
    pub fn reason(&self, section: &str, needle: &str) -> Option<u64> {
        self.reasons
            .get(section)?
            .iter()
            .find(|(_, text)| text.contains(needle))
            .map(|(n, _)| *n)
    }
}

fn number(text: &str) -> Option<u64> {
    text.trim().replace(',', "").parse().ok()
}

/// Reads `sim-report.md`'s summary lines, its lowering table and its
/// per-section reasons.
pub fn parse_sim_report(text: &str) -> SimSummary {
    let mut out = SimSummary::default();
    let mut part = "";
    let mut reasons_of: Option<String> = None;
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            part = if h.starts_with("Sections (the lowering)") {
                "lowering"
            } else {
                "other"
            };
            reasons_of = None;
            continue;
        }
        if let Some(h) = line.strip_prefix("### ") {
            reasons_of = (part == "lowering")
                .then(|| h.strip_suffix(": reasons").map(str::to_owned))
                .flatten();
            continue;
        }
        if let Some(rest) = line.strip_prefix("- Programs (`.int`): ") {
            out.programs = number(rest.split(' ').next().unwrap_or(""));
        } else if let Some(rest) = line.strip_prefix("- Build errors: ") {
            out.build_errors = number(rest);
        } else if part == "lowering" && reasons_of.is_none() && line.starts_with("| ") {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            if cells.len() == 5
                && let (Some(compiled), Some(folded), Some(dropped), Some(fallback)) = (
                    number(cells[1]),
                    number(cells[2]),
                    number(cells[3]),
                    number(cells[4]),
                )
            {
                out.sections.push(SectionRow {
                    name: cells[0].to_owned(),
                    compiled,
                    folded,
                    dropped,
                    fallback,
                });
            }
        } else if let Some(section) = &reasons_of
            && let Some(rest) = line.strip_prefix("- ")
            && let Some((n, text)) = rest.split_once(" × ")
            && let Some(n) = number(n)
        {
            let text = text.split(" (first: ").next().unwrap_or(text);
            out.reasons
                .entry(section.clone())
                .or_default()
                .push((n, text.to_owned()));
        }
    }
    out
}

// ---- The MIR ---------------------------------------------------------------

/// One stage of a quest record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageInfo {
    pub index: i32,
    /// A log entry of the stage completes the quest (`QSDT` bit 0).
    pub completes: bool,
}

/// A quest record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestInfo {
    /// `file.esm:xxxxxx`.
    pub form: String,
    pub editor_id: String,
    pub name: Option<String>,
    pub objectives: u32,
    /// Start-game enabled (`DATA` bit 0).
    pub start_enabled: bool,
    /// Stages ascending.
    pub stages: Vec<StageInfo>,
    /// The quests a log entry's next-quest link names (form keys).
    pub next: Vec<String>,
}

impl QuestInfo {
    /// The content file the record comes from.
    pub fn file(&self) -> String {
        file_of(&self.form).unwrap_or_default()
    }
    /// Player-visible: a name and an objective (what gets a Pip-Boy
    /// journal, `transpile::quest`).
    pub fn visible(&self) -> bool {
        self.objectives > 0 && self.name.as_ref().is_some_and(|n| !n.trim().is_empty())
    }
    /// The key the build's globals use (`MF_QUEST_<key>_*`).
    pub fn key(&self) -> String {
        transpile::ir::global_name(if self.editor_id.is_empty() {
            &self.form
        } else {
            &self.editor_id
        })
    }
    /// The stages that complete the quest: those with a completing log
    /// entry; with none in the data, the last stage (a documented default).
    pub fn completing(&self) -> (Vec<i32>, bool) {
        let flagged: Vec<i32> = self
            .stages
            .iter()
            .filter(|s| s.completes)
            .map(|s| s.index)
            .collect();
        if !flagged.is_empty() {
            return (flagged, true);
        }
        (
            self.stages.last().map(|s| s.index).into_iter().collect(),
            false,
        )
    }
}

/// The MIR's facts the scoreboard uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MirFacts {
    pub game: String,
    /// The content files, in load order.
    pub files: Vec<String>,
    pub quests: Vec<QuestInfo>,
    /// Per content file, INFO records by topic type, and response lines.
    pub infos: BTreeMap<String, BTreeMap<i64, u64>>,
    pub responses: BTreeMap<String, u64>,
}

/// Reads the MIR directory of a world (`<world>/mir`).
pub fn read_mir(mir_dir: &Path) -> Result<MirFacts, String> {
    let mir = mir::Mir::open(mir_dir).map_err(|e| format!("{}: {e}", mir_dir.display()))?;
    let mut facts = MirFacts {
        game: mir.manifest().game.id().to_owned(),
        files: mir
            .manifest()
            .plugins
            .iter()
            .map(|p| p.name.to_ascii_lowercase())
            .collect(),
        ..MirFacts::default()
    };
    let records = mir.records().map_err(|e| e.to_string())?;
    let conn = records.connection();
    let fail = |e: &dyn std::fmt::Display| format!("{}: records: {e}", mir_dir.display());
    let mut by_form: BTreeMap<String, QuestInfo> = BTreeMap::new();
    {
        let mut st = conn
            .prepare("SELECT form, editor_id, name, flags, objectives FROM quests ORDER BY form")
            .map_err(|e| fail(&e))?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| fail(&e))?;
        for row in rows {
            let (form, editor_id, name, flags, objectives) = row.map_err(|e| fail(&e))?;
            by_form.insert(
                form.clone(),
                QuestInfo {
                    form,
                    editor_id: editor_id.unwrap_or_default(),
                    name,
                    objectives: u32::try_from(objectives).unwrap_or(0),
                    start_enabled: flags.unwrap_or(0) & 1 != 0,
                    ..QuestInfo::default()
                },
            );
        }
    }
    {
        let mut st = conn
            .prepare("SELECT quest, stage, flags, next_quest FROM quest_stages ORDER BY quest, stage, entry")
            .map_err(|e| fail(&e))?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| fail(&e))?;
        for row in rows {
            let (quest, stage, flags, next) = row.map_err(|e| fail(&e))?;
            let Some(q) = by_form.get_mut(&quest) else {
                continue;
            };
            let stage = i32::try_from(stage).unwrap_or(0);
            let completes = flags.unwrap_or(0) & 1 != 0;
            match q.stages.iter_mut().find(|s| s.index == stage) {
                Some(s) => s.completes |= completes,
                None => q.stages.push(StageInfo {
                    index: stage,
                    completes,
                }),
            }
            if let Some(n) = next
                && !q.next.contains(&n)
            {
                q.next.push(n);
            }
        }
    }
    for q in by_form.values_mut() {
        q.stages.sort_by_key(|s| s.index);
    }
    facts.quests = by_form.into_values().collect();
    {
        let mut st = conn
            .prepare(
                "SELECT i.form, t.topic_type FROM infos i LEFT JOIN topics t ON i.topic = t.form",
            )
            .map_err(|e| fail(&e))?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .map_err(|e| fail(&e))?;
        for row in rows {
            let (form, kind) = row.map_err(|e| fail(&e))?;
            *facts
                .infos
                .entry(file_of(&form).unwrap_or_default())
                .or_default()
                .entry(kind.unwrap_or(-1))
                .or_default() += 1;
        }
    }
    {
        let mut st = conn
            .prepare("SELECT info FROM info_responses")
            .map_err(|e| fail(&e))?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| fail(&e))?;
        for row in rows {
            let info = row.map_err(|e| fail(&e))?;
            *facts
                .responses
                .entry(file_of(&info).unwrap_or_default())
                .or_default() += 1;
        }
    }
    Ok(facts)
}

// ---- Scenarios -------------------------------------------------------------

/// One scenario file, as the scoreboard counts it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScenarioInfo {
    /// The file name.
    pub file: String,
    pub name: String,
    /// `fo3` or `fnv`: the file's `game`, else its name's prefix.
    pub game: Option<String>,
    /// A played run (`"no_shortcuts": true`).
    pub played: bool,
    /// Every step's `do` word, in order.
    pub kinds: Vec<String>,
    /// The content files its references name.
    pub files: BTreeSet<String>,
    /// `assert_quest_stage` steps: quest, stage, and whether the
    /// assertion holds only at or past the stage (`==`, `>=`, `>`).
    pub asserted: Vec<(String, i32, bool)>,
}

/// The content files a text names in form keys (`name.esm:xxxxxx`).
pub fn files_named(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    for ext in [".esm:", ".esp:"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(ext) {
            let dot = from + at;
            from = dot + ext.len();
            let mut start = dot;
            while start > 0 {
                let c = bytes[start - 1];
                if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b' ' | b'.') {
                    start -= 1;
                } else {
                    break;
                }
            }
            let name = lower[start..dot + ext.len() - 1].trim().to_owned();
            let hex = &lower[from..lower.len().min(from + 6)];
            if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) && name.len() > 4 {
                out.insert(name);
            }
        }
    }
    out
}

/// Reads one scenario file with the strict parser.
pub fn scenario_info(file: &str, text: &str) -> Result<ScenarioInfo, String> {
    let s = scenario::parse(text).map_err(|e| format!("{file}: {e}"))?;
    let game = s.game.clone().or_else(|| {
        ["fnv_", "fo3_"]
            .iter()
            .find(|p| file.starts_with(*p))
            .map(|p| p.trim_end_matches('_').to_owned())
    });
    let asserted = s
        .steps
        .iter()
        .filter_map(|step| match &step.action {
            scenario::Action::AssertQuestStage {
                quest,
                stage,
                compare,
                ..
            } => Some((
                quest.clone(),
                *stage,
                matches!(
                    compare,
                    scenario::Compare::Eq | scenario::Compare::Ge | scenario::Compare::Gt
                ),
            )),
            _ => None,
        })
        .collect();
    Ok(ScenarioInfo {
        file: file.to_owned(),
        name: s.name.clone(),
        game,
        played: s.no_shortcuts,
        kinds: s
            .steps
            .iter()
            .map(|st| st.action.kind().to_owned())
            .collect(),
        files: files_named(text),
        asserted,
    })
}

/// Every `*.json` scenario of a directory, by file name. A file that does
/// not parse is an error: the scoreboard never skips a scenario quietly.
pub fn read_scenarios(dir: &Path) -> Result<Vec<ScenarioInfo>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(io(dir))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        let file = path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(scenario_info(&file, &text)?);
    }
    Ok(out)
}

// ---- Story runs ------------------------------------------------------------

/// What one story run reached, from its `stages.json` or, for a run made
/// before it was written, its `evidence.json` and `story-index.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunSeen {
    /// The evidence directory.
    pub dir: String,
    pub scenario: String,
    pub game: String,
    pub played: bool,
    /// `stages.json`, or `evidence.json` (the probes read only what the
    /// scenario's assertions asked for).
    pub source: &'static str,
    pub log: StageLog,
    /// The `fights` rows' results.
    pub fights: Vec<String>,
}

#[derive(Deserialize)]
struct EvidenceFile {
    scenario: String,
    #[serde(default)]
    evidence: Evidence,
}

#[derive(Deserialize, Default)]
struct IndexFile {
    #[serde(default)]
    game: String,
    #[serde(default)]
    globals: BTreeMap<String, GlobalEntry>,
    #[serde(default)]
    quests: BTreeMap<String, QuestEntry>,
}

#[derive(Deserialize)]
struct GlobalEntry {
    index: u32,
    #[serde(default)]
    initial: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct QuestEntry {
    stage: Option<u32>,
    flags: Option<u32>,
    done: Vec<u32>,
    pend: Vec<u32>,
    stages: Vec<i32>,
}

/// Evidence directories under `root` (`story/<slug>/evidence.json`,
/// up to five levels down), sorted.
pub fn find_evidence(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if dir.join("evidence.json").is_file() {
            out.push(dir.to_path_buf());
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let mut dirs: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n != "run"))
            .collect();
        dirs.sort();
        for d in dirs {
            walk(&d, depth - 1, out);
        }
    }
    let mut out = Vec::new();
    walk(root, 5, &mut out);
    out
}

/// Reads one evidence directory. `scenarios` gives the played flag of an
/// older run (by scenario name); `endings` the world's `endgame.txt` rows.
pub fn read_run(
    dir: &Path,
    scenarios: &[ScenarioInfo],
    endings: &[WatchEnding],
) -> Result<RunSeen, String> {
    let evidence_path = dir.join("evidence.json");
    let text = std::fs::read_to_string(&evidence_path).map_err(io(&evidence_path))?;
    let file: EvidenceFile =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", evidence_path.display()))?;
    let fights = file
        .evidence
        .fights
        .values()
        .map(|f| f.result.clone())
        .collect();
    let stages_path = dir.join(evidence::STAGES_FILE);
    if stages_path.is_file() {
        let text = std::fs::read_to_string(&stages_path).map_err(io(&stages_path))?;
        let log: StageLog =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", stages_path.display()))?;
        return Ok(RunSeen {
            dir: dir.display().to_string(),
            scenario: log.scenario.clone(),
            game: log.game.clone(),
            played: log.played,
            source: "stages.json",
            log,
            fights,
        });
    }
    // An older run: its build's names beside it (`<out>/story-index.json`).
    let index_path = dir
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join(crate::story::index::FILE_NAME))
        .ok_or_else(|| format!("{}: no story-index.json above it", dir.display()))?;
    let text = std::fs::read_to_string(&index_path).map_err(io(&index_path))?;
    let index: IndexFile =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", index_path.display()))?;
    let globals: BTreeMap<String, IndexGlobal> = index
        .globals
        .into_iter()
        .map(|(k, g)| {
            (
                k,
                IndexGlobal {
                    index: g.index,
                    initial: g.initial,
                },
            )
        })
        .collect();
    let quests: BTreeMap<String, IndexQuest> = index
        .quests
        .into_iter()
        .map(|(k, q)| {
            (
                k,
                IndexQuest {
                    stage: q.stage,
                    flags: q.flags,
                    done: q.done,
                    pend: q.pend,
                    stages: q.stages,
                },
            )
        })
        .collect();
    let watch = StageWatch::new(&quests, &globals, endings.to_vec());
    let played = scenarios
        .iter()
        .find(|s| s.name == file.scenario)
        .is_some_and(|s| s.played);
    let log = evidence::stage_log(
        &file.scenario,
        &index.game,
        played,
        &watch,
        &BTreeMap::new(),
        &file.evidence,
    );
    Ok(RunSeen {
        dir: dir.display().to_string(),
        scenario: file.scenario,
        game: index.game,
        played,
        source: "evidence.json",
        log,
        fights,
    })
}

// ---- The layer -------------------------------------------------------------

/// Dialogue message lines that carry a sound (`{n}{sound}{text}` with a
/// sound) and all lines, over `text/english/dialog/*.msg`.
pub fn voiced_lines(layer: &Path) -> Result<(u64, u64), String> {
    let dir = layer.join("text").join("english").join("dialog");
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Ok((0, 0));
    };
    let (mut voiced, mut all) = (0u64, 0u64);
    for entry in read.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("msg"))
        {
            continue;
        }
        let text = read_latin1(&path)?;
        for line in text.lines() {
            let line = line.trim_start();
            if !line.starts_with('{') {
                continue;
            }
            let mut fields = line.splitn(4, '{').skip(1);
            let (Some(_n), Some(sound)) = (fields.next(), fields.next()) else {
                continue;
            };
            all += 1;
            if !sound.trim_end_matches('}').trim().is_empty() {
                voiced += 1;
            }
        }
    }
    Ok((voiced, all))
}

/// Reads a program's string literal table (SPEC-004 §2.5) and inserts every
/// lowercased voice sound key (`<prefix>/v_...`) it holds into `out`.
pub fn int_sound_keys(file: &str, image: &[u8], out: &mut BTreeSet<String>) -> Result<(), String> {
    const BOOTSTRAP: usize = 42;
    let be32 = |at: usize| -> Result<u32, String> {
        image
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| format!("{file}: the program ends before byte {at:#x}"))
    };
    let count = be32(BOOTSTRAP)? as usize;
    if count > 65_536 {
        return Err(format!("{file}: {count} procedures"));
    }
    let identifiers = BOOTSTRAP + 4 + 24 * count;
    let names_len = be32(identifiers)? as usize;
    let literal_word = identifiers + 4 + names_len + 4;
    let literals = be32(literal_word)?;
    if literals == u32::MAX {
        return Ok(());
    }
    let start = literal_word + 4;
    let end = start
        .checked_add(literals as usize)
        .filter(|&e| e <= image.len())
        .ok_or_else(|| format!("{file}: the literal table runs past the program"))?;
    let mut at = start;
    while at < end {
        let size = image
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
            .filter(|size| *size > 0 && at + 2 + *size <= end)
            .ok_or_else(|| format!("{file}: bad literal record at byte {at:#x}"))?;
        let record = &image[at + 2..at + 2 + size];
        let nul = record
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| format!("{file}: literal at byte {at:#x} has no NUL"))?;
        if let Ok(text) = std::str::from_utf8(&record[..nul]) {
            let trimmed = text.trim();
            if trimmed.contains("/v_") || trimmed.contains("/V_") {
                out.insert(trimmed.to_ascii_lowercase());
            }
        }
        at += 2 + size;
    }
    Ok(())
}

/// Distinct engine voice sound keys referenced by the layer: non-empty
/// `{sound}` fields in `text/english/dialog/*.msg` and `<prefix>/v_...` string
/// literals in `scripts/*.int` (`mod_speak` bark/speech calls), lowercased.
pub fn voiced_sound_keys(layer: &Path) -> Result<BTreeSet<String>, String> {
    let mut keys = BTreeSet::new();
    let dialog_dir = layer.join("text").join("english").join("dialog");
    if let Ok(read) = std::fs::read_dir(&dialog_dir) {
        let mut msg_files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("msg")))
            .collect();
        msg_files.sort();
        for path in msg_files {
            let text = read_latin1(&path)?;
            for line in text.lines() {
                let line = line.trim_start();
                if !line.starts_with('{') {
                    continue;
                }
                let mut fields = line.splitn(4, '{').skip(1);
                let (Some(_n), Some(sound)) = (fields.next(), fields.next()) else {
                    continue;
                };
                let key = sound
                    .split('}')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if !key.is_empty() {
                    keys.insert(key);
                }
            }
        }
    }
    let scripts_dir = layer.join("scripts");
    if let Ok(read) = std::fs::read_dir(&scripts_dir) {
        let mut int_files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("int")))
            .collect();
        int_files.sort();
        for path in int_files {
            let bytes = std::fs::read(&path).map_err(io(&path))?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            int_sound_keys(&name, &bytes, &mut keys)?;
        }
    }
    Ok(keys)
}

/// The sizes of every program under the layer's `scripts/`.
pub fn program_sizes(layer: &Path) -> Result<Vec<super::load::ProgramSize>, String> {
    let dir = layer.join("scripts");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(io(&dir))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("int")))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let bytes = std::fs::read(&path).map_err(io(&path))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(super::load::measure(&name, &bytes).map_err(|e| format!("{name}: {e}"))?);
    }
    Ok(out)
}

/// The engine's check bundles under `<world>/engine-check/` (headless
/// autoplay runs, `vault-autoplay-bundle`): runs, ticks, and those that
/// did not end clean.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bundles {
    pub runs: u64,
    pub ticks: u64,
    pub not_clean: Vec<String>,
}

/// Reads the check bundles.
pub fn engine_checks(world: &Path) -> Bundles {
    let mut out = Bundles::default();
    let Ok(read) = std::fs::read_dir(world.join("engine-check")) else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join("manifest.json")) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if v.get("format").and_then(|f| f.as_str()) != Some("vault-autoplay-bundle") {
            continue;
        }
        out.runs += 1;
        out.ticks += v.get("ticks").and_then(|t| t.as_u64()).unwrap_or(0);
        let report = std::fs::read_to_string(dir.join("report.txt")).unwrap_or_default();
        let clean = report
            .lines()
            .next()
            .is_some_and(|l| l.trim() == "result: clean");
        if !clean || v.get("failure").is_some_and(|f| !f.is_null()) {
            out.not_clean.push(
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        }
    }
    out
}

/// A main-quest list (`--main-quests`): per content file, the quests'
/// editor ids.
///
/// ```toml
/// [[content]]
/// file = "falloutnv.esm"
/// main_quests = ["VCG01", "VMQ01"]
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MainQuests {
    #[serde(default)]
    pub content: Vec<MainQuestsOf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MainQuestsOf {
    pub file: String,
    pub main_quests: Vec<String>,
}

/// Reads a main-quest list.
pub fn read_main_quests(path: &Path) -> Result<MainQuests, String> {
    let text = std::fs::read_to_string(path).map_err(io(path))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
