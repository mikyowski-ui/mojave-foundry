//! Back-end-only types (task T8): what [`crate::lower::lower_layer`] needs
//! beyond the IR, and what it returns beyond [`crate::ir::Lowered`].
//!
//! None of this is IR: it never reaches a snapshot. [`LowerFacts`] carries
//! the facts the lowering reads that the module does not hold today (the
//! placement index, item PIDs, the scripts of non-actor bases, locks and the
//! plugin's game settings); [`LoweredPlan`] is what the `sim` stage needs to
//! finish the layer (map attachments, manifest rows) and to write the
//! report (per-section counts, program list).

use std::collections::{BTreeMap, BTreeSet};

use emit::map::ScriptAttachment;

use crate::ir::{FormKey, Placement, SimId};

/// A map's source cells with their hex ranges (first and last hex,
/// inclusive): [`LowerFacts::cell_hexes`].
pub type CellHexes = Vec<(FormKey, Vec<[i32; 2]>)>;

/// What the lowering reads besides the module. Every field may be empty:
/// the lowering then drops what needs it and counts the loss.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LowerFacts {
    /// The placement index (contracts 11.2): maps, hexes, elevations, PIDs
    /// and object ids. Without it no program is attached to a map and no
    /// reference slot resolves.
    pub placement: Placement,
    /// Base form to PID for forms that are not placed (items the items
    /// stage converted: keys, items `AddItem` gives). A placed base's PID
    /// is also taken from [`Self::placement`].
    pub pids: BTreeMap<FormKey, u32>,
    /// Non-actor base form (door, container, activator, item) to its object
    /// script ([`crate::ir::SimKind::Script`]). The IR names the scripts of
    /// actor bases only (`Actor::script`).
    pub base_scripts: BTreeMap<FormKey, SimId>,
    /// Map stems that are interiors (`IsInInterior`).
    pub interiors: BTreeSet<String>,
    /// The source cells each map stands for, by map stem (`GetInCell`,
    /// `GetInWorldspace`): the cells its own references stand in. A
    /// district or hub pocket holds several, an interior one; a stub map
    /// none. Empty: the lowering knows no cells and reads both as 0,
    /// reported as a fallback.
    pub map_cells: BTreeMap<String, BTreeSet<FormKey>>,
    /// What is known of the cells of [`Self::map_cells`] and of the cells
    /// the module's code names.
    pub cells: BTreeMap<FormKey, CellFact>,
    /// The hexes of each source cell of a map made of several exterior
    /// cells (a whole-world exterior: `map-sim.json`'s cells), by map
    /// stem: each cell with its hex ranges (first and last hex, inclusive;
    /// every elevation alike). `GetInCell` of a cell some of whose map's
    /// hexes are in it and some not asks the subject's hex. Empty: a map's
    /// answer is that of its cells as a whole.
    pub cell_hexes: BTreeMap<String, CellHexes>,
    /// How the layer registers its programs' script rows.
    pub script_rows: ScriptRows,
    /// The world map area (`data/city.txt`) each map marker reference
    /// stands in, for the markers in a built area of the layer (`ShowMap`
    /// marks it known, contracts 11.10). Empty: `ShowMap` only records the
    /// marker's visibility.
    pub marker_areas: BTreeMap<FormKey, u32>,
    /// The world map area (`data/city.txt`) of the map each placed
    /// reference and marker stands on (its own placement, not a presence
    /// copy), for a whole-world layer: `SetObjectiveDisplayed` marks the
    /// areas of the objective's targets known, as the source's world map
    /// shows a displayed objective's target. Empty: nothing is marked.
    pub reference_areas: BTreeMap<FormKey, u32>,
    /// The number of the layer's start map, where a new game begins (a
    /// whole-world layer's plan `start`). The new-game hand-off sets the
    /// stage 0 of a quest only its own code starts only on this map
    /// (contracts 11.19). `None`: on whatever map the game starts.
    pub start_map: Option<u32>,
}

/// How a layer gives its programs script rows (the engine's script index,
/// SPEC-024a §2.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptRows {
    /// `[[scripts]]` rows of the layer's manifest (gap S closed at engine
    /// `92c24dc`, kept at `c35b55c`): no `scripts.lst` ships, and each program's row is
    /// registered with its file and local count
    /// ([`LoweredPlan::script_rows`]). The rows start at
    /// [`crate::numbering::script_block`] of `key` (a stable name of the
    /// layer, so that two converted layers stack on distinct rows), or
    /// right after the base list with no key.
    Manifest {
        /// The layer's stable name.
        key: Option<String>,
    },
    /// A whole copy of the base `scripts/scripts.lst` with the rows
    /// appended (owner decision 7, before gap S closed).
    List,
}

impl Default for ScriptRows {
    fn default() -> Self {
        Self::Manifest { key: None }
    }
}

/// What a reader was made for (for the report).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReaderWhat {
    /// A terminal record (the terminal or a sub-terminal).
    Terminal,
    /// A terminal item's text or note, shown after the item ran.
    ItemText,
    /// A message box with buttons.
    MessageBox,
    /// A note item, opened from the world or the inventory.
    Note,
}

/// One reader the layer registers (`[[readers]]`, SPEC-024a Revision 7):
/// its id and its typed description, which the `sim` stage hands to
/// `emit::ModLayer::register_reader` (that writes the definition, the
/// message file and the manifest row). The description keeps the writer's
/// limits (module notes of `codegen::readers`), so registering it does not
/// fail on real data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderSpec {
    /// `[a-z0-9_-]`, 1 to 32 bytes: made from the program's script row (or
    /// the layer's script block for a message box), so it is unique across
    /// stacked converted layers.
    pub id: String,
    /// The source form it was made for.
    pub owner: String,
    /// What it was made for.
    pub what: ReaderWhat,
    /// The reader.
    pub reader: emit::Reader,
}

/// A leveled item list as the lowering resolved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeveledPlan {
    /// The list.
    pub list: FormKey,
    /// Its items with their counts and PIDs (`None`: no prototype; that
    /// item is left out of the calls).
    pub items: Vec<(FormKey, i32, Option<u32>)>,
}

/// One `[[scripts]]` row of the layer's manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRowPlan {
    /// `<stem>.int`.
    pub file: String,
    /// The script index (the row; its dialogue list is `index + 1`).
    pub index: u32,
    /// Its local variable count.
    pub local_vars: u32,
}

/// A source cell as the lowering sees it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CellFact {
    /// Its editor id, when it has one (`GetInCell` matches by prefix).
    pub editor_id: Option<String>,
    /// The worldspace of an exterior cell.
    pub worldspace: Option<FormKey>,
    /// An interior.
    pub interior: bool,
}

impl CellFact {
    /// Whether a reference standing in this cell (`at`, this fact's form)
    /// is "in" `cell` (`wanted`, with its fact) by `GetInCell`'s rule: the
    /// same cell, or a cell whose editor id begins with `wanted`'s
    /// (compared without case). A wanted cell with no editor id matches
    /// itself only.
    pub fn in_cell(
        at: &FormKey,
        fact: Option<&CellFact>,
        wanted: &FormKey,
        of: Option<&CellFact>,
    ) -> bool {
        if at == wanted {
            return true;
        }
        let (Some(have), Some(want)) = (
            fact.and_then(|f| f.editor_id.as_deref()),
            of.and_then(|f| f.editor_id.as_deref()),
        ) else {
            return false;
        };
        !want.is_empty()
            && have.len() >= want.len()
            && have.as_bytes()[..want.len()].eq_ignore_ascii_case(want.as_bytes())
    }
}

impl LowerFacts {
    /// The facts of a slice: its placement, nothing else.
    pub fn of_slice(slice: &crate::ir::SimSlice) -> Self {
        Self {
            placement: slice.placement.clone(),
            ..Self::default()
        }
    }

    /// The references that stand for their maps' cells in
    /// [`Self::add_cells`]: every placed object that is neither a
    /// presence copy (it stands in for an actor of another map) nor a
    /// marker (a marker may lie outside the map's cells), as
    /// `(map stem, reference)`, sorted.
    pub fn cell_references(&self) -> Vec<(String, FormKey)> {
        let mut out: Vec<(String, FormKey)> = self
            .placement
            .objects
            .iter()
            .filter(|o| !o.presence && !o.marker)
            .filter_map(|o| Some((o.map.clone(), o.reference.clone()?)))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Fills [`Self::map_cells`] and [`Self::cells`]: each map's cells are
    /// those `references` (map stem, reference) stand in
    /// ([`crate::source::SourceRef::standing_cell`]); the cells the
    /// module's `GetInCell` and `GetInWorldspace` calls name get their
    /// editor id from the plugin list's names.
    pub fn add_cells(
        &mut self,
        source: &crate::source::SimSource,
        module: &crate::ir::Module,
        references: impl IntoIterator<Item = (String, FormKey)>,
    ) {
        let fact = |cell: &crate::source::SourceCell| CellFact {
            editor_id: cell.editor_id.clone().filter(|e| !e.is_empty()),
            worldspace: cell.worldspace.clone(),
            interior: cell.interior,
        };
        for (map, reference) in references {
            let Some(cell) = source.refs.get(&reference).and_then(|r| r.standing_cell()) else {
                continue;
            };
            self.map_cells.entry(map).or_default().insert(cell.clone());
            if let Some(c) = source.cells.get(cell) {
                self.cells.entry(cell.clone()).or_insert_with(|| fact(c));
            }
        }
        let named = crate::items::cells_named(module);
        if named.is_empty() {
            return;
        }
        for name in &source.names {
            if name.sig == "CELL" && named.contains(&name.form) {
                self.cells
                    .entry(name.form.clone())
                    .or_insert_with(|| CellFact {
                        editor_id: Some(name.editor_id.clone()).filter(|e| !e.is_empty()),
                        ..CellFact::default()
                    });
            }
        }
    }
}

/// The quest script delay when a quest has none (spec 5.6, calibration).
pub const QUEST_DELAY_SECONDS: f32 = 5.0;

/// Everything [`crate::lower::lower_layer`] makes.
#[derive(Debug, Clone, PartialEq)]
pub struct LowerOutput {
    /// The layer's files and the lowering's diagnostics.
    pub lowered: crate::ir::Lowered,
    /// What the `sim` stage needs to finish the layer and the report.
    pub plan: LoweredPlan,
}

/// The lowering's plan: programs, attachments, manifest rows, counts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoweredPlan {
    /// Every program, in `scripts.lst` row order.
    pub programs: Vec<ProgramPlan>,
    /// Per map, the script records to attach (`emit::map::attach_scripts`)
    /// and the map script's row; sorted by map stem.
    pub maps: Vec<MapPlan>,
    /// `[[global_scripts]]` rows (spec 5.11).
    pub global_scripts: Vec<GlobalScriptRow>,
    /// `[[hooks]]` rows (spec 5.11).
    pub hooks: Vec<HookRow>,
    /// `[[scripts]]` rows, in row order ([`ScriptRows::Manifest`]; empty
    /// when a whole `scripts.lst` ships).
    pub script_rows: Vec<ScriptRowPlan>,
    /// How each leveled item list an item call names was resolved
    /// ([`crate::items::resolve_leveled`]), by list.
    pub leveled: Vec<LeveledPlan>,
    /// The readers the layer registers (`[[readers]]`, SPEC-024a Revision
    /// 7): terminals, message boxes with buttons, notes; sorted by id.
    pub readers: Vec<ReaderSpec>,
    /// What the readers could not express, for the report: (owner, what).
    pub reader_notes: Vec<(String, String)>,
    /// The report's counts (spec 10.5).
    pub counts: Counts,
    /// The report's summary line.
    pub summary: Summary,
    /// Each program's assembler source, by stem (for the report, the debug
    /// overlay and the program cache of spec 10.3).
    pub sources: BTreeMap<String, String>,
    /// The programs that could not be compiled and fell back to an empty
    /// program (each also counted and named in a diagnostic). Empty when
    /// every program compiled.
    pub fallbacks: Vec<ProgramFallback>,
}

/// One program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPlan {
    /// The file stem (`md000001`).
    pub stem: String,
    /// Its `scripts.lst` row (0-based script index).
    pub row: u32,
    /// What it is: `map`, `critter`, `object`, `terminal`, `note`,
    /// `dispatcher`.
    pub kind: &'static str,
    /// The source form it was made for (map stem for a map script).
    pub owner: String,
    /// The `scripts.lst` comment (editor id).
    pub editor_id: String,
    /// The local variable count of its row.
    pub local_vars: u32,
    /// Its procedures, in record order.
    pub procedures: Vec<String>,
    /// Whether it has a dialogue message file.
    pub messages: bool,
}

/// The script records of one map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPlan {
    /// The map's stem.
    pub map: String,
    /// The map's number.
    pub map_number: u32,
    /// The map script's row, when the map has one.
    pub map_script: Option<u32>,
    /// The object attachments.
    pub attachments: Vec<ScriptAttachment>,
}

/// A `[[global_scripts]]` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalScriptRow {
    /// `<stem>.int`.
    pub file: String,
    /// Steps between runs of `start`.
    pub repeat: u32,
    /// The script type, 0 to 3.
    pub kind: u32,
}

/// A `[[hooks]]` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRow {
    /// The hook point (`HOOK_GAMEMODECHANGE`).
    pub point: String,
    /// `<stem>.int`.
    pub file: String,
    /// The procedure.
    pub procedure: String,
}

/// The summary of spec 10.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Summary {
    /// Programs written.
    pub programs: u32,
    /// `scripts.lst` rows added.
    pub rows: u32,
    /// Campaign globals added.
    pub globals: u32,
    /// Message records written (dialogue and shared files).
    pub messages: u32,
    /// Holodisk rows added.
    pub holodisks: u32,
    /// `quests.txt` rows added.
    pub quest_rows: u32,
    /// Text characters changed by the MSG adapter (braces, characters
    /// outside Windows-1252, controls).
    pub text_changes: u32,
}

/// Per-section counts (spec 10.5).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counts {
    /// INFOs, topics, options, checks.
    pub dialogue: SectionCounts,
    /// Script blocks and statements.
    pub scripts: SectionCounts,
    /// Quests, stages, objectives.
    pub quests: SectionCounts,
    /// Enable groups and their children.
    pub state: SectionCounts,
    /// Terminals, notes, locks.
    pub terminals: SectionCounts,
    /// Packages.
    pub packages: SectionCounts,
}

/// The counts of one section, with the reasons for every loss.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SectionCounts {
    /// Lowered to engine words.
    pub compiled: u32,
    /// Decided at build time (folded to a constant, or folded away).
    pub folded: u32,
    /// Not lowered, by design or because something is missing.
    pub dropped: u32,
    /// Lowered with a fallback value.
    pub fallback: u32,
    /// Why, for the folded, dropped and fallback ones.
    pub reasons: BTreeMap<String, Reason>,
}

/// One reason line of the report.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reason {
    /// How many.
    pub count: u32,
    /// The first owners, by editor id or form, at most
    /// [`Reason::OWNERS`].
    pub owners: Vec<String>,
}

impl Reason {
    /// How many owners a reason keeps.
    pub const OWNERS: usize = 5;
}

/// What a count is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// [`SectionCounts::compiled`].
    Compiled,
    /// [`SectionCounts::folded`].
    Folded,
    /// [`SectionCounts::dropped`].
    Dropped,
    /// [`SectionCounts::fallback`].
    Fallback,
}

impl SectionCounts {
    /// Counts one item; a reason is kept for everything but a plain
    /// compile.
    pub fn count(&mut self, outcome: Outcome, reason: &str, owner: &str) {
        match outcome {
            Outcome::Compiled => self.compiled += 1,
            Outcome::Folded => self.folded += 1,
            Outcome::Dropped => self.dropped += 1,
            Outcome::Fallback => self.fallback += 1,
        }
        if outcome == Outcome::Compiled && reason.is_empty() {
            return;
        }
        let entry = self.reasons.entry(reason.to_owned()).or_default();
        entry.count += 1;
        if entry.owners.len() < Reason::OWNERS && !entry.owners.iter().any(|o| o == owner) {
            entry.owners.push(owner.to_owned());
        }
    }
}

/// A program that fell back to an empty program ([`LoweredPlan::fallbacks`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramFallback {
    /// Its stem.
    pub stem: String,
    /// Its kind (`critter`, `object`, ...).
    pub kind: &'static str,
    /// What it is for.
    pub owner: String,
    /// Why it could not be compiled.
    pub reason: String,
}
