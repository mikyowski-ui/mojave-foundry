//! What the build reads: plain, serialisable copies of the MIR records it
//! needs, with every form resolved to a [`FormKey`]. [`load`] fills it
//! from a MIR; tests fill it by hand. Every map is keyed by form and every
//! list is in file order, so [`crate::build::build_module`] is a pure
//! function of it.
//!
//! The fields that the extraction does not decode yet (task T1: package
//! flags, `INFO` `KNAM`, typed `GLOB`/`MESG`/`FACT`, AI data) are here
//! with the shape the build expects; [`load`] fills what today's MIR has.

mod corpus;
mod load;
mod resolve_form;
mod startup;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub use corpus::{Corpus, EmbeddedScript};
pub use load::FAILURE_TOPIC;
pub use load::{load, load_corpus};
pub use resolve_form::FormResolver;
pub use startup::{StartupCall, StartupKind, apply_startup_calls, startup_calls};

use crate::ir::{AiData, FormKey, RecordStats, Region};
use crate::obscript::{self, DeclaredVar, NameTable};

/// The effects of an `ALCH` record that hold for the player at hand
/// ([`crate::effects`]), as far as crippled limbs go.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimbAid {
    /// One is a stimpak's (type 34): it mends one limb.
    pub one: bool,
    /// One restores limbs (type 35): it mends all.
    pub all: bool,
    /// The scripts of the others (type 1), each with how many seconds its
    /// effect lasts.
    pub scripts: BTreeMap<FormKey, u32>,
    /// One is of any other type.
    pub other: bool,
}

/// The comparison value of a condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CondValue {
    /// A literal.
    Literal(f64),
    /// A `GLOB`.
    Global(FormKey),
}

/// One condition (`CTDA`), as stored, with its parameters also read as
/// forms where they resolve to one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceCondition {
    /// The function index.
    pub function: u16,
    /// `==`, `!=`, `>`, `>=`, `<`, `<=`, or the stored code of an unknown
    /// comparison (`"6"`, `"7"`).
    pub comparison: String,
    /// The comparison value.
    pub value: CondValue,
    /// The first parameter, as stored.
    pub param1: u32,
    /// The second parameter, as stored.
    pub param2: u32,
    /// `param1` as a form of the plugin list, when it is one.
    pub param1_form: Option<FormKey>,
    /// `param2` as a form of the plugin list, when it is one.
    pub param2_form: Option<FormKey>,
    /// 0 subject, 1 target, 2 reference, 3 combat target, 4 linked
    /// reference.
    pub run_on: u32,
    /// The reference for run-on 2.
    pub reference: Option<FormKey>,
    /// OR-ed with the next condition.
    pub is_or: bool,
}

impl SourceCondition {
    /// A condition on the subject comparing `function` with a literal.
    pub fn literal(function: u16, comparison: &str, value: f64) -> Self {
        Self {
            function,
            comparison: comparison.to_owned(),
            value: CondValue::Literal(value),
            param1: 0,
            param2: 0,
            param1_form: None,
            param2_form: None,
            run_on: 0,
            reference: None,
            is_or: false,
        }
    }

    /// Sets the first parameter to a form.
    #[must_use]
    pub fn with_form(mut self, form: FormKey) -> Self {
        self.param1_form = Some(form);
        self
    }

    /// Sets the raw parameters.
    #[must_use]
    pub fn with_params(mut self, param1: u32, param2: u32) -> Self {
        self.param1 = param1;
        self.param2 = param2;
        self
    }

    /// Sets the run-on target.
    #[must_use]
    pub fn on(mut self, run_on: u32, reference: Option<FormKey>) -> Self {
        self.run_on = run_on;
        self.reference = reference;
        self
    }

    /// Sets the OR flag.
    #[must_use]
    pub fn or(mut self) -> Self {
        self.is_or = true;
        self
    }
}

/// A script embedded in another record.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SourceBody {
    /// The source text.
    pub source: String,
    /// Its variables (`SLSD`/`SCVR`), usually none.
    pub vars: Vec<DeclaredVar>,
    /// Its reference list (`SCRO`), resolved, in order.
    pub references: Vec<FormKey>,
}

/// A script record (`SCPT`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceScript {
    /// Editor id.
    pub editor_id: Option<String>,
    /// 0 object, 1 quest, 0x100 effect.
    pub script_type: u32,
    /// The script.
    pub body: SourceBody,
}

/// One response of an `INFO`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceResponse {
    /// The response number.
    pub number: u8,
    /// Emotion type.
    pub emotion_type: u32,
    /// Emotion value.
    pub emotion_value: i32,
    /// The text.
    pub text: String,
}

/// A response group (`INFO`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// The topic.
    pub topic: FormKey,
    /// The quest (`QSTI`).
    pub quest: Option<FormKey>,
    /// File order inside the topic group: (plugin load index, offset).
    pub order: (u32, u64),
    /// The dialogue type.
    pub info_type: u8,
    /// Who says the next line of a conversation, as stored: 0 the other
    /// party, 1 the same one.
    #[serde(default)]
    pub next_speaker: u8,
    /// The two flag bytes, little-endian.
    pub flags: u16,
    /// The speaker (`ANAM`).
    pub speaker: Option<FormKey>,
    /// The prompt (`RNAM`).
    pub prompt: Option<String>,
    /// Responses, in order.
    pub responses: Vec<SourceResponse>,
    /// Conditions, in order.
    pub conditions: Vec<SourceCondition>,
    /// `TCLT`.
    pub choices: Vec<FormKey>,
    /// `TCLF`.
    pub link_from: Vec<FormKey>,
    /// `NAME`.
    pub add_topics: Vec<FormKey>,
    /// The script before `NEXT`.
    pub begin: Option<SourceBody>,
    /// The script after `NEXT`.
    pub end: Option<SourceBody>,
    /// `DNAM`, as stored.
    pub challenge: Option<u32>,
    /// `KNAM`: the check's label actor value, by its stored number, when
    /// it names an actor value record whose editor id the build knows.
    pub label: Option<u32>,
    /// `KNAM` as stored: the label record (an actor value or a perk).
    #[serde(default)]
    pub knam: Option<FormKey>,
    /// The signature of the `KNAM` record (`AVIF`, `PERK`).
    #[serde(default)]
    pub knam_sig: Option<String>,
    /// `TCFU` (New Vegas): the INFOs said right after this one, the first
    /// whose conditions pass, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_up: Vec<FormKey>,
}

/// A dialogue topic (`DIAL`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceTopic {
    /// Editor id.
    pub editor_id: Option<String>,
    /// The topic text.
    pub name: Option<String>,
    /// The type.
    pub topic_type: u8,
    /// The flags.
    pub flags: u8,
    /// `PNAM`.
    pub priority: f32,
}

/// A stage log entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceLogEntry {
    /// `QSDT`.
    pub flags: u8,
    /// Conditions.
    pub conditions: Vec<SourceCondition>,
    /// Log text.
    pub text: Option<String>,
    /// Result script.
    pub script: Option<SourceBody>,
    /// `NAM0`.
    pub next_quest: Option<FormKey>,
}

/// A quest stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceStage {
    /// Index.
    pub index: i16,
    /// Log entries, in order.
    pub entries: Vec<SourceLogEntry>,
}

/// A quest objective.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceObjective {
    /// Index.
    pub index: i32,
    /// Text.
    pub text: Option<String>,
    /// Targets and their conditions.
    pub targets: Vec<(FormKey, Vec<SourceCondition>)>,
}

/// A quest (`QUST`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceQuest {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Name.
    pub name: Option<String>,
    /// The quest script.
    pub script: Option<FormKey>,
    /// `DATA` flags.
    pub flags: u8,
    /// `DATA` priority.
    pub priority: u8,
    /// `DATA` delay.
    pub delay: Option<f32>,
    /// Stages, in order.
    pub stages: Vec<SourceStage>,
    /// Objectives, in order.
    pub objectives: Vec<SourceObjective>,
    /// The quest's own conditions (`CTDA` of the `QUST`), which every INFO
    /// of the quest must also pass.
    #[serde(default)]
    pub conditions: Vec<SourceCondition>,
}

/// A global (`GLOB`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceGlobal {
    /// Editor id.
    pub editor_id: Option<String>,
    /// `FNAM`: `s` short, `l` long, `f` float.
    pub kind: char,
    /// `FLTV`.
    pub value: f32,
}

/// A terminal menu item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceMenuItem {
    /// Text.
    pub text: Option<String>,
    /// Result text.
    pub result: Option<String>,
    /// Flags; bit 0 adds the display note.
    pub flags: u8,
    /// The note shown.
    pub display_note: Option<FormKey>,
    /// The sub-terminal.
    pub sub_terminal: Option<FormKey>,
    /// The item's script.
    pub script: Option<SourceBody>,
    /// Conditions.
    pub conditions: Vec<SourceCondition>,
}

/// A terminal (`TERM`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceTerminal {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Header.
    pub header: Option<String>,
    /// Difficulty.
    pub difficulty: u8,
    /// Flags.
    pub flags: u8,
    /// Server type.
    pub server: u8,
    /// Password note.
    pub password_note: Option<FormKey>,
    /// Menu items.
    pub items: Vec<SourceMenuItem>,
}

/// A note (`NOTE`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceNote {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Title.
    pub title: Option<String>,
    /// 0 sound, 1 text, 2 image, 3 voice.
    pub note_type: u8,
    /// Text.
    pub text: Option<String>,
    /// A voice note's topic.
    pub topic: Option<FormKey>,
    /// The sound.
    pub sound: Option<FormKey>,
    /// An image note's texture.
    pub texture: Option<String>,
}

/// A package location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLocation {
    /// Type, as stored.
    pub location_type: i32,
    /// The form, for the types whose value is one.
    pub form: Option<FormKey>,
    /// The raw value.
    pub value: u32,
    /// Radius.
    pub radius: i32,
}

/// A package target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceTarget {
    /// Type, as stored.
    pub target_type: i32,
    /// The form.
    pub form: Option<FormKey>,
    /// The raw value.
    pub value: u32,
    /// Count or distance.
    pub count: i32,
}

/// An AI package (`PACK`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourcePackage {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Type.
    pub package_type: u8,
    /// General flags.
    pub flags: u32,
    /// Behaviour flags (task T1; 0 today).
    pub behaviour_flags: u16,
    /// Type-specific flags (task T1; 0 today).
    pub type_flags: u16,
    /// `(month, day of week, date, hour, duration)`, when stored.
    pub schedule: Option<(i8, i8, u8, i8, i32)>,
    /// Location.
    pub location: Option<SourceLocation>,
    /// Target.
    pub target: Option<SourceTarget>,
    /// Conditions.
    pub conditions: Vec<SourceCondition>,
    /// Begin, end and change scripts, by event.
    pub events: Vec<(crate::ir::PackageEvent, Option<SourceBody>)>,
    /// A dialogue package's topic (`TNAM` of a type 15 package), when it
    /// names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<FormKey>,
    /// Whether a patrol starts over at the end of its chain of points
    /// (`PKPT`); `None` when the record does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patrol_repeats: Option<bool>,
}

/// How a package uses its weapon (`PKW3`) and at whom (`PTD2`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceShooting {
    /// At whom or what.
    pub target: Option<SourceTarget>,
    /// Flags: `1` always hit, `0x100` do no damage, `0x100_0000` hold fire
    /// when blocked.
    pub flags: u32,
    /// How many bursts; `None`: it repeats.
    pub bursts: Option<u16>,
    /// Shots in a burst, least and most.
    pub shots: (u16, u16),
    /// Seconds between bursts, least and most.
    pub pause: (f32, f32),
}

impl SourceShooting {
    /// Reads a `PKW3` (24 bytes).
    pub fn read(data: &[u8], target: Option<SourceTarget>) -> Option<Self> {
        let short = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
        let float = |at: usize| Some(f32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let repeats = *data.get(5)? != 0;
        Some(Self {
            target,
            flags: u32::from_le_bytes(data.get(..4)?.try_into().ok()?),
            bursts: (!repeats).then_some(short(6)?),
            shots: (short(8)?, short(10)?),
            pause: (float(12)?, float(16)?),
        })
    }
}

/// A weapon (`WEAP`), as far as a scripted shot needs it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SourceWeapon {
    /// Damage of a shot or blow.
    pub damage: i32,
    /// Its animation family (`mir::weapon_family`); empty for none.
    pub family: String,
    /// Its animation type (the first word of its `DNAM`).
    #[serde(default)]
    pub animation_type: u32,
}

/// What a patrolling actor does at a placed reference (`XPRD` and what
/// follows it).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SourcePatrolPoint {
    /// How long it waits there, seconds.
    pub idle_time: f64,
    /// The topic it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<FormKey>,
    /// The script it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<SourceBody>,
    /// Where it is, for one with a stay in a town
    /// ([`crate::patrol_rounds::LEAST_STOP`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<SourcePosition>,
}

/// A place in a worldspace of the source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourcePosition {
    /// The worldspace; `None` indoors.
    pub world: Option<FormKey>,
    /// East and north, in the source's units.
    pub at: [f64; 2],
}

/// An actor base (`NPC_`, `CREA`, `LVLN`, `LVLC`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceActor {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Signature.
    pub sig: String,
    /// Object script.
    pub script: Option<FormKey>,
    /// Packages, in order.
    pub packages: Vec<FormKey>,
    /// Factions and ranks, in order.
    pub factions: Vec<(FormKey, i8)>,
    /// Voice type.
    pub voice: Option<FormKey>,
    /// Race.
    pub race: Option<FormKey>,
    /// Class.
    pub class: Option<FormKey>,
    /// Female.
    pub female: bool,
    /// `ACBS` flags.
    pub actor_flags: u32,
    /// AI data (task T1; `None` today).
    pub ai: Option<AiData>,
}

impl SourceActor {
    /// `ACBS` flag bit 1, "essential".
    pub fn essential(&self) -> bool {
        self.actor_flags & 0x02 != 0
    }
}

/// A base object of a placed reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceBase {
    /// Signature.
    pub sig: String,
    /// Editor id.
    pub editor_id: Option<String>,
    /// Script.
    pub script: Option<FormKey>,
}

/// A placed reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    /// `REFR`, `ACHR`, `ACRE`.
    pub sig: String,
    /// Editor id.
    pub editor_id: Option<String>,
    /// Base.
    pub base: Option<FormKey>,
    /// Linked reference.
    pub linked_ref: Option<FormKey>,
    /// Enable parent and the opposite flag.
    pub enable_parent: Option<(FormKey, bool)>,
    /// Starts disabled.
    pub initially_disabled: bool,
    /// Persistent.
    pub persistent: bool,
    /// The lock level (255 key only) and the key, when locked.
    #[serde(default)]
    pub lock: Option<(u8, Option<FormKey>)>,
    /// The cell it stands in.
    #[serde(default)]
    pub cell: Option<FormKey>,
    /// The exterior grid cell its position lies in, when [`Self::cell`] is
    /// the worldspace's persistent cell (a persistent reference of an
    /// exterior is filed there, not in its grid cell); left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_cell: Option<FormKey>,
}

impl SourceRef {
    /// The cell the reference stands in for `GetInCell`: its grid cell
    /// when it is filed in a persistent cell, else its own cell.
    pub fn standing_cell(&self) -> Option<&FormKey> {
        self.grid_cell.as_ref().or(self.cell.as_ref())
    }
}

/// A door with a lock on one of its sides ([`SimSource::cell_doors`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceDoor {
    /// The cell it stands in.
    pub cell: FormKey,
    /// Whose it is: a person's base or a faction.
    pub owner: Option<FormKey>,
    /// Its own lock's level.
    pub lock: Option<u8>,
    /// The side in another cell, when it leads to one.
    pub other: Option<FormKey>,
    /// Whose that side is.
    pub other_owner: Option<FormKey>,
}

/// A leveled item list (`LVLI`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SourceLeveled {
    /// Chance in percent that the list gives nothing (`LVLD`).
    #[serde(default)]
    pub chance_none: u8,
    /// Flags (`LVLF`): `0x01` all levels, `0x02` each, `0x04` use all.
    #[serde(default)]
    pub flags: u8,
    /// The entries (`LVLO`), in file order: level, form, count.
    pub entries: Vec<(i16, FormKey, i16)>,
}

impl SourceLeveled {
    /// "Use all": every entry is given.
    pub fn uses_all(&self) -> bool {
        self.flags & 0x04 != 0
    }
}

/// A cell (`CELL`) a reference of the slice stands in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SourceCell {
    /// Editor id, as stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    /// The worldspace of an exterior cell (its persistent cell included).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worldspace: Option<FormKey>,
    /// An interior cell.
    #[serde(default)]
    pub interior: bool,
}

/// A message (`MESG`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceMessage {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Title.
    pub title: Option<String>,
    /// Text.
    pub text: Option<String>,
    /// Flags (`DNAM`): `0x01` message box, `0x02` auto display.
    pub flags: u32,
    /// Buttons, in order, with their conditions.
    pub buttons: Vec<(String, Vec<SourceCondition>)>,
}

/// One relation of a faction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRelation {
    /// The other faction.
    pub other: FormKey,
    /// Disposition modifier.
    pub modifier: i32,
    /// Group combat reaction: 0 neutral, 1 enemy, 2 ally, 3 friend.
    pub reaction: Option<u32>,
}

/// A faction (`FACT`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFaction {
    /// Editor id.
    pub editor_id: Option<String>,
    /// First flag byte: `0x01` hidden from the player, `0x02` evil.
    pub flags: u8,
    /// Second flag byte: `0x01` tracks crime.
    pub flags2: u8,
    /// Relations, in order.
    pub relations: Vec<SourceRelation>,
}

/// One editor id of the plugin list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceName {
    /// The form.
    pub form: FormKey,
    /// Its signature.
    pub sig: String,
    /// The editor id, as stored.
    pub editor_id: String,
}

/// Which way a placed thing points, and where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFacing {
    /// About the vertical (`rz`) and up or down (`rx`), in thousandths of a
    /// radian.
    pub turn: [i32; 2],
    /// Its place in its cell or world, in game units.
    pub at: [i32; 3],
}

/// How a placed thing lies and how large its model is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SourceTrodden {
    /// Its turn about the vertical, in thousandths of a radian.
    pub turn: i32,
    /// Its scale, in thousandths.
    pub scale: i32,
    /// The model's bounds along its own X and Y, least and most, in game
    /// units (`OBND`).
    pub bounds: [[i32; 2]; 2],
    /// How far the model reaches above where the thing is placed.
    pub top: i32,
}

/// Everything the build reads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SimSource {
    /// `mir::GameVariant::id`.
    pub game: String,
    /// The plugins, in load order, lowercase.
    pub plugins: Vec<String>,
    /// Every editor id of the plugin list, by form.
    pub names: Vec<SourceName>,
    /// The base of every placed reference with an editor id, and of every
    /// reference the slice places.
    pub ref_bases: BTreeMap<FormKey, FormKey>,
    /// The script of every record that has one; an actor's by its template
    /// (`docs/contracts.md` 14.93).
    pub base_scripts: BTreeMap<FormKey, FormKey>,
    /// The only placed reference of each actor base placed exactly once.
    pub unique_refs: BTreeMap<FormKey, FormKey>,
    /// The slice's references, their enable parents and linked references.
    pub refs: BTreeMap<FormKey, SourceRef>,
    /// The patrol points among them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub patrol_points: BTreeMap<FormKey, SourcePatrolPoint>,
    /// The bases of the slice's references.
    pub bases: BTreeMap<FormKey, SourceBase>,
    /// The actor bases among them.
    pub actors: BTreeMap<FormKey, SourceActor>,
    /// The race of the player's own base record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_race: Option<FormKey>,
    /// The `ACBS` figures of [`Self::actors`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub record_stats: BTreeMap<FormKey, RecordStats>,
    /// Those of [`Self::actors`] whose creature record, after its model
    /// template, says they cannot move ([`crate::immobile::FLAG_IMMOBILE`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub immobile: BTreeSet<FormKey>,
    /// Those of them the records call a robot: turrets ([`crate::aim`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub turrets: BTreeSet<FormKey>,
    /// The races whose own flag says "child" ([`crate::helpers::RACE_CHILD`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub child_races: BTreeSet<FormKey>,
    /// Every region with an area.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<FormKey, Region>,
    /// The grid place of each exterior cell of [`Self::cells`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_grids: BTreeMap<FormKey, [i32; 2]>,
    /// Every script record.
    pub scripts: BTreeMap<FormKey, SourceScript>,
    /// The topics the slice's INFOs belong to or name.
    pub topics: BTreeMap<FormKey, SourceTopic>,
    /// The INFOs the slice's actors can say.
    pub infos: BTreeMap<FormKey, SourceInfo>,
    /// Of each topic that borrows lines of other topics (New Vegas): all
    /// its lines, its own and the borrowed, in the order they are asked.
    pub shared_lines: BTreeMap<FormKey, Vec<FormKey>>,
    /// The lines topics borrow that no plugin has: topic and line.
    pub lost_lines: Vec<(FormKey, FormKey)>,
    /// Every quest.
    pub quests: BTreeMap<FormKey, SourceQuest>,
    /// Every global.
    pub globals: BTreeMap<FormKey, SourceGlobal>,
    /// The slice's terminals and their sub-terminals.
    pub terminals: BTreeMap<FormKey, SourceTerminal>,
    /// Every note.
    pub notes: BTreeMap<FormKey, SourceNote>,
    /// The packages of the slice's actors.
    pub packages: BTreeMap<FormKey, SourcePackage>,
    /// The numeric game settings, by name (`fSpeechChallengeMultiplier`).
    #[serde(default)]
    pub settings: BTreeMap<String, f64>,
    /// The books that teach a skill when read (`BOOK` `DATA`, its second
    /// byte): the skill as an actor value (contracts 14.102).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_books: BTreeMap<FormKey, u8>,
    /// What may mend crippled limbs or give something when used: the `ALCH`
    /// records with an effect of such a type or with a script (contracts
    /// 14.158, 14.171, 14.172).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limb_aids: BTreeMap<FormKey, LimbAid>,
    /// The perks that multiply the damage of every weapon, with the factor
    /// in percent (contracts 14.175).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub damage_perks: BTreeMap<FormKey, i32>,
    /// The placed beds whose owner is the player (contracts 14.160): `FURN`
    /// whose `MNAM` says one sleeps in it, `XOWN` the player's base record.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub own_beds: BTreeSet<FormKey>,
    /// Unscripted water activators (`ACTI` with `WNAM` -> `WATR` `XNAM` ->
    /// `SPEL`): their drinking health/radiation effect (contracts 14.170).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub water_sources: BTreeMap<FormKey, crate::effects::WaterEffect>,
    /// The perks that add points to a skill book (a `PERK` entry of point 11
    /// that adds a value), with the value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub book_perks: BTreeMap<FormKey, i32>,
    /// The destruction data of the slice's bases that have some.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub destruction: BTreeMap<FormKey, crate::destruction::Destruction>,
    /// The explosions their stages name. The hexes and the damage to people
    /// are for who converts to fill in (contracts 14.193).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blasts: BTreeMap<FormKey, crate::destruction::Blast>,
    /// The placed things whose script has a trigger block, by reference, with
    /// what says where a step is on one (contracts 14.187).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trodden: BTreeMap<FormKey, SourceTrodden>,
    /// How the packages that use a weapon shoot (`PKW3`), by package.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shooting: BTreeMap<FormKey, SourceShooting>,
    /// Which way the slice's activators and markers point, and where they
    /// are. Only when a script fires a weapon (contracts 14.184).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub facings: BTreeMap<FormKey, SourceFacing>,
    /// Every weapon.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub weapons: BTreeMap<FormKey, SourceWeapon>,
    /// Every message.
    #[serde(default)]
    pub messages: BTreeMap<FormKey, SourceMessage>,
    /// Every faction.
    #[serde(default)]
    pub factions: BTreeMap<FormKey, SourceFaction>,
    /// The response lines of each voice note's topic, in file order (spec
    /// 9.2: holotapes as text), by topic.
    #[serde(default)]
    pub voice_lines: BTreeMap<FormKey, Vec<String>>,
    /// Every form list (`FLST`): its members (`LNAM`), in order, for
    /// `IsInList` (spec 4.8).
    #[serde(default)]
    pub form_lists: BTreeMap<FormKey, Vec<FormKey>>,
    /// Every leveled item list (`LVLI`), for the item calls that name one
    /// ([`crate::items::resolve_leveled`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub leveled: BTreeMap<FormKey, SourceLeveled>,
    /// The cells the slice's references stand in ([`SourceRef::cell`] and
    /// [`SourceRef::grid_cell`]), for `GetInCell` and `GetInWorldspace`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cells: BTreeMap<FormKey, SourceCell>,
    /// The doors to another cell with a lock whose other side has none, with
    /// that other side ([`crate::ir::Module::lock_pairs`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lock_pairs: BTreeMap<FormKey, FormKey>,
    /// Every door to another cell with its other side
    /// ([`crate::comes_in`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_pairs: BTreeMap<FormKey, FormKey>,
    /// The doors of the interior cells with a lock on either side.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_doors: BTreeMap<FormKey, SourceDoor>,
    /// The packages that lock or unlock doors and name a place: its interior
    /// cell, if it has one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub package_cells: BTreeMap<FormKey, Option<FormKey>>,
    /// Every reputation (`REPU`, New Vegas): its scale, for the reputation
    /// globals and thresholds ([`crate::runtime_state`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reputations: BTreeMap<FormKey, SourceReputation>,
    /// Every map marker reference (a reference of the `MapMarker` static,
    /// with its `FNAM` flags), for `ShowMap` and `GetMapMarkerVisible`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub map_markers: BTreeMap<FormKey, SourceMarker>,
    /// Every leveled NPC and creature list (`LVLN`, `LVLC`), for
    /// `PlaceLeveledActorAtMe` and `PlaceAtMe` of a list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub leveled_actors: BTreeMap<FormKey, SourceLeveled>,
    /// Every `(list, item)` pair already applied to [`Self::leveled`] or
    /// [`Self::leveled_actors`] by [`apply_startup_calls`], so runtime
    /// lowering treats those startup calls as compiled no-ops.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub startup_leveled_applied: BTreeSet<(FormKey, FormKey)>,
    /// The inventory items and leveled lists of each placed container base
    /// (`CONT`) in the slice, in record order, for runtime
    /// `AddItemToLeveledList` vendor restocking ([`crate::list_injection`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub container_inventories: BTreeMap<FormKey, Vec<FormKey>>,
    /// The topics that are a voice note's own and have a line with a result
    /// script ([`crate::recordings`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub recording_topics: BTreeSet<FormKey>,
    /// The voice notes on such a topic that a placed container or person of
    /// the slice carries: the player can gain them though no code names them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub carried_recordings: BTreeSet<FormKey>,
    /// Every quest record defined or overridden by a non-base plugin
    /// (`owner > 0` in load order), including master-0-injected add-on quests
    /// whose [`FormKey`] carries the base master's plugin prefix.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub addon_quests: BTreeSet<FormKey>,
    /// The activation parents (`XAPR`) of the slice's references, and of
    /// every reference joined to one of them by such links
    /// ([`crate::activation_parents`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activate_parents: Vec<SourceActivateParent>,
    /// The slice's inner doors whose base has no display name: the player's
    /// hand finds nothing to use there, only scripts and activation parents
    /// open them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub nameless_doors: BTreeSet<FormKey>,
    /// The slice's inner doors that stand open at first (`ONAM`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub open_doors: BTreeSet<FormKey>,
}

/// One activation parent link of a placed reference (`XAPR`, `XAPD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceActivateParent {
    /// The reference activated.
    pub child: FormKey,
    /// Its base (also of a child the slice does not place).
    pub child_base: Option<FormKey>,
    /// The reference whose activation activates it.
    pub parent: FormKey,
    /// The parent's base.
    pub parent_base: Option<FormKey>,
    /// Seconds between the two.
    pub delay: f64,
    /// Only its parents activate the child, not the player's hand.
    pub parent_only: bool,
}

/// A reputation (`REPU`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceReputation {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Its value (`DATA`): the scale the fame and infamy thresholds are
    /// fractions of.
    pub value: f32,
}

/// A map marker reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMarker {
    /// Editor id of the reference.
    pub editor_id: Option<String>,
    /// `FNAM` flags: `0x01` visible from the start, `0x02` can travel to.
    pub flags: u8,
    /// The cell it stands in.
    pub cell: Option<FormKey>,
}

impl SimSource {
    /// The name table: every editor id, every script's variables, every
    /// quest's script, every reference's base, every base's script and
    /// every form list.
    pub fn name_table(&self) -> NameTable {
        let mut names = NameTable::new();
        names.set_plugins(self.plugins.clone());
        for name in &self.names {
            names.add_form(&name.editor_id, name.form.clone(), &name.sig);
        }
        for (form, script) in &self.scripts {
            names.set_script_vars(
                form.clone(),
                obscript::declarations(&script.body.source, &script.body.vars),
            );
        }
        for (form, quest) in &self.quests {
            if let Some(script) = &quest.script {
                names.set_quest_script(form.clone(), script.clone());
            }
        }
        for (reference, base) in &self.ref_bases {
            names.set_ref_base(reference.clone(), base.clone());
        }
        for (base, script) in &self.base_scripts {
            names.set_base_script(base.clone(), script.clone());
        }
        for (base, reference) in &self.unique_refs {
            names.set_unique_ref(base.clone(), reference.clone());
        }
        for (list, members) in &self.form_lists {
            names.set_form_list(list.clone(), members.clone());
        }
        names
    }
}
