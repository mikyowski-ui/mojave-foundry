//! The audit's document: what `storyline-audit.json` holds and what the
//! markdown summary is written from. Every list is sorted and every map
//! is a `BTreeMap`, so two runs give the same bytes.

use std::collections::BTreeMap;

use serde::Serialize;

/// The JSON schema version.
pub const SCHEMA: u32 = 1;

/// A form with its editor id and record type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct FormRef {
    /// `"<plugin>:<local id>"`.
    pub form: String,
    /// The record type.
    pub sig: String,
    /// The editor id, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
}

/// One class's definition.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClassDefinition {
    pub name: String,
    pub definition: String,
}

/// One function's use across the whole plugin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FunctionUsage {
    /// The function.
    pub name: String,
    /// Calls (or condition terms).
    pub calls: u64,
    /// Calls by class.
    pub by_class: BTreeMap<String, u64>,
    /// The class most of its calls have (a tie goes to the later class).
    pub class: String,
    /// Calls in a blocker class (fallback, dropped, unknown).
    pub blocker_calls: u64,
    /// Quests (script, stage scripts, own INFOs) that use it at all.
    pub quests: u64,
    /// Quests that use it in a blocker class.
    pub quests_blocked: u64,
    /// The commonest reasons with their counts, at most three, over every
    /// call (a supported call's reason included).
    pub reasons: Vec<(String, u64)>,
    /// The commonest reasons of its gameplay blocker calls only (blocker
    /// class, not `cosmetic_noop`), at most three: what a blocker table
    /// shows, so that a row never names the reason of its lowered calls.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocker_reasons: Vec<(String, u64)>,
    /// Of its blocker calls, those reported as `cosmetic_noop` (script
    /// calls only).
    #[serde(skip_serializing_if = "is_zero")]
    pub cosmetic_noop_calls: u64,
    /// Blocker calls that are not `cosmetic_noop`.
    pub gameplay_blocker_calls: u64,
    /// Quests that use it in a blocker class other than as a
    /// `cosmetic_noop` call.
    pub quests_gameplay_blocked: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Shares of a set of calls, in percent rounded to two decimals (0 when
/// there are no calls).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Shares {
    /// `supported`.
    pub supported_pct: f64,
    /// `supported` and `supported_given_facts`.
    pub supported_or_given_facts_pct: f64,
    /// `fallback`, `dropped` and `unknown`.
    pub blocker_pct: f64,
}

impl Shares {
    /// The shares of a by-class tally over `calls`.
    pub fn of(by_class: &BTreeMap<String, u64>, calls: u64) -> Self {
        let get = |c: &str| by_class.get(c).copied().unwrap_or(0);
        let pct = |n: u64| {
            if calls == 0 {
                0.0
            } else {
                (n as f64 * 10_000.0 / calls as f64).round() / 100.0
            }
        };
        let supported = get("supported");
        let facts = get("supported_given_facts");
        let blockers = get("fallback") + get("dropped") + get("unknown");
        Self {
            supported_pct: pct(supported),
            supported_or_given_facts_pct: pct(supported + facts),
            blocker_pct: pct(blockers),
        }
    }
}

/// The gameplay-effective figures: the calls with every `cosmetic_noop`
/// call left out.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Gameplay {
    /// Calls left out as `cosmetic_noop`.
    pub cosmetic_noop: u64,
    /// The remaining calls (the denominator).
    pub calls: u64,
    /// The remaining calls by lowering class (every class listed).
    pub by_class: BTreeMap<String, u64>,
    /// Their shares.
    pub shares: Shares,
}

/// The use of script or condition functions across the whole plugin.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Usage {
    /// Calls (or condition terms).
    pub calls: u64,
    /// Calls by class (every class listed).
    pub by_class: BTreeMap<String, u64>,
    /// Distinct functions.
    pub distinct: u64,
    /// Distinct functions by their class.
    pub distinct_by_class: BTreeMap<String, u64>,
    /// Every function, by name.
    pub functions: Vec<FunctionUsage>,
    /// The raw shares of every call.
    pub shares: Shares,
    /// The gameplay-effective figures (script calls only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gameplay: Option<Gameplay>,
}

/// One function's `cosmetic_noop` calls.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CosmeticFunction {
    /// The function, as the script function list names it.
    pub name: String,
    /// Its `cosmetic_noop` calls.
    pub calls: u64,
    /// Those calls by lowering class.
    pub by_class: BTreeMap<String, u64>,
}

/// The report-level `cosmetic_noop` class.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct CosmeticNoop {
    /// What the class means.
    pub definition: String,
    /// The cosmetic table: `Name (Alias, ...)`.
    pub table: Vec<String>,
    /// Script calls in the class.
    pub calls: u64,
    /// The functions with such calls, by name.
    pub functions: Vec<CosmeticFunction>,
}

/// A quest script variable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Variable {
    pub index: u32,
    pub name: String,
    /// `short`, `long`, `int` (an integer the declaration does not say),
    /// `float` or `ref`.
    pub ty: String,
}

/// One function of a quest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct QuestFunction {
    /// `script` (quest script, stage scripts, the quest's INFO scripts) or
    /// `condition` (the quest's, its stage entries', objective targets' and
    /// its INFOs' conditions).
    pub kind: String,
    pub name: String,
    pub class: String,
    pub calls: u64,
    /// The commonest reason.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// These calls are `cosmetic_noop` (their lowering class is `class`).
    #[serde(skip_serializing_if = "is_false")]
    pub cosmetic_noop: bool,
}

/// One quest.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestAudit {
    pub form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    pub priority: u8,
    /// `DATA` flags, as stored.
    pub flags: u8,
    pub start_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<FormRef>,
    /// Every stage index, in file order.
    pub stages: Vec<i16>,
    /// Log entries over all stages.
    pub stage_entries: u32,
    /// Every objective index, in file order.
    pub objectives: Vec<i32>,
    pub variables: Vec<Variable>,
    pub globals: Vec<FormRef>,
    pub characters: Vec<FormRef>,
    pub items: Vec<FormRef>,
    pub locations: Vec<FormRef>,
    /// Its INFOs and their topics.
    pub infos: u32,
    pub topics: u32,
    /// Script calls by class.
    pub script_classes: BTreeMap<String, u64>,
    /// Of them, `cosmetic_noop` calls.
    pub script_cosmetic_noop: u64,
    /// Condition terms by class.
    pub condition_classes: BTreeMap<String, u64>,
    pub functions: Vec<QuestFunction>,
}

/// One creature skeleton.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skeleton {
    /// The skeleton's model path, normalised (or a note when it cannot be
    /// told).
    pub path: String,
    /// Its folder.
    pub folder: String,
    /// Creature records with it.
    pub creatures: u64,
    /// Creature records whose model comes from a leveled template list
    /// that can give it (each such record counts once per skeleton its
    /// list can give).
    pub creatures_via_template: u64,
    /// Placed creatures whose base has it.
    pub placed: u64,
    /// Placed creatures whose model comes from a leveled list (a template
    /// list, or a leveled base) that can give it.
    pub placed_via_leveled: u64,
    /// Quests that reference a creature with it.
    pub quests: u64,
}

/// One worldspace.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Worldspace {
    pub form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Exterior cells with a grid position.
    pub cells: u64,
    /// Exterior cells something is placed in.
    pub cells_with_references: u64,
    /// `[min x, min y, max x, max y]` of the grid cells.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid: Option<[i32; 4]>,
    pub references: u64,
    pub persistent_references: u64,
    pub map_markers: u64,
    /// Interior clusters that hang off it.
    pub interior_clusters: u64,
}

/// A group of interior cells joined by teleport doors.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cluster {
    /// Its first cell's form.
    pub id: String,
    pub cells: Vec<FormRef>,
    /// Doors from it to a worldspace.
    pub exterior_doors: u64,
    /// The worldspace it hangs off (none: no door leads out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worldspace: Option<FormRef>,
    /// The map marker nearest its doors there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<FormRef>,
}

/// Clusters grouped by the worldspace and marker they hang off.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Anchor {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worldspace: Option<FormRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<FormRef>,
    pub clusters: u64,
    pub cells: u64,
}

/// Interiors.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Interiors {
    pub cells: u64,
    pub clusters: u64,
    /// Clusters with no door to a worldspace.
    pub isolated_clusters: u64,
    /// Clusters of one cell.
    pub single_cell_clusters: u64,
    /// Teleport doors read, and those whose destination is not in the
    /// plugin.
    pub teleport_doors: u64,
    pub unresolved_doors: u64,
    pub anchors: Vec<Anchor>,
    pub list: Vec<Cluster>,
}

/// Raw totals for comparison with format limits.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Limits {
    /// Exterior grid cells over every worldspace.
    pub exterior_cells: u64,
    /// Of them, cells something is placed in.
    pub exterior_cells_with_references: u64,
    pub interior_cells: u64,
    pub interior_clusters: u64,
    /// Maps if each exterior cell with references and each interior cell
    /// became one map.
    pub maps_one_per_cell: u64,
    /// Script records by type (`object`, `quest`, `effect`).
    pub script_records: BTreeMap<String, u64>,
    /// Embedded scripts with source, by owner (`stage`, `info`,
    /// `terminal`, `package`).
    pub embedded_scripts: BTreeMap<String, u64>,
    /// Globals the lowering would create, by purpose: quest state (stage,
    /// flags, done and pending words, objectives), quest variables (every
    /// quest script variable: an upper bound; the lowering makes one per
    /// variable some code uses), source globals, say-once flags.
    pub globals: BTreeMap<String, u64>,
    pub globals_total: u64,
    pub quests: u64,
    pub quest_stages: u64,
    pub quest_objectives: u64,
    pub dialogue_topics: u64,
    pub dialogue_infos: u64,
    pub dialogue_lines: u64,
    /// Item records by type.
    pub items: BTreeMap<String, u64>,
    pub items_total: u64,
    pub npc_records: u64,
    pub creature_records: u64,
    pub factions: u64,
    pub placed_references: u64,
    pub placed_npcs: u64,
    pub placed_creatures: u64,
    pub terminals: u64,
    pub notes: u64,
    pub messages: u64,
}

/// What the front end could not read.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct FrontEnd {
    /// Scripts compiled (records and embedded).
    pub scripts: u64,
    /// Of them, with at least one error diagnostic.
    pub scripts_with_errors: u64,
    /// Statements that did not parse; their calls are not counted.
    pub unparsed_statements: u64,
    /// Bare names in expressions that resolve to nothing (an unknown
    /// function with no arguments, or a misspelt variable), by name; not
    /// counted as calls.
    pub unresolved_names: u64,
    pub unresolved_top: Vec<(String, u64)>,
    /// Distinct probes the lowering ran.
    pub probes: u64,
    /// Records that did not decode.
    pub bad_records: u64,
}

/// The whole audit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Audit {
    pub schema: u32,
    pub game: String,
    pub plugin: String,
    pub classes: Vec<ClassDefinition>,
    pub method: Vec<String>,
    /// Records by type.
    pub records: BTreeMap<String, u64>,
    pub front_end: FrontEnd,
    pub scripts: Usage,
    pub conditions: Usage,
    /// The report-level `cosmetic_noop` class of script calls.
    pub cosmetic_noop: CosmeticNoop,
    pub quests: Vec<QuestAudit>,
    pub creature_skeletons: Vec<Skeleton>,
    pub worldspaces: Vec<Worldspace>,
    pub interiors: Interiors,
    pub engine_limits: Limits,
}
