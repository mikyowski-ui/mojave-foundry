//! The module and the inputs and outputs of the two entry points
//! (contracts 11.1, spec 3.9; `SimSlice`, `SimConfig`, `Placement`,
//! `BaseFiles` and `Lowered` are settled here, task T2).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::dialogue::{CheckSettings, Dialogue, Info, Topic};
use super::id::{FormKey, SimId, Text};
use super::package::{ActorRun, HexAt, Package};
use super::quest::{Journal, Quest};
use super::script::Script;
use super::world::{
    Actor, EnableGroup, Global, Holodisk, Lock, MessageBox, Note, RefEntry, StateChild, Terminal,
    TerminalProgram,
};
use crate::diag::Diag;

/// Everything the front end built, in [`SimId`] order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Module {
    /// Every text, indexed by [`super::TextId`].
    pub texts: Vec<Text>,
    /// Topics.
    pub topics: BTreeMap<SimId, Topic>,
    /// INFOs.
    pub infos: BTreeMap<SimId, Info>,
    /// Compiled scripts, records and result scripts.
    pub scripts: BTreeMap<SimId, Script>,
    /// Quests.
    pub quests: BTreeMap<SimId, Quest>,
    /// Campaign globals the layer adds.
    pub globals: BTreeMap<SimId, Global>,
    /// Packages.
    pub packages: BTreeMap<SimId, Package>,
    /// Enable-parent groups.
    pub groups: BTreeMap<SimId, EnableGroup>,
    /// Terminals.
    pub terminals: BTreeMap<SimId, Terminal>,
    /// Notes.
    pub notes: BTreeMap<SimId, Note>,
    /// The placed references something needs.
    pub refs: BTreeMap<FormKey, RefEntry>,
    /// The actor bases placed in the slice.
    pub actors: BTreeMap<FormKey, Actor>,
    /// The report's source: everything not tied to one script.
    pub diagnostics: Vec<Diag>,
    // ---- task T5 and T6 (additive; absent in older snapshots)
    /// Per-speaker dialogues ([`crate::dialogue`]), by speaker base.
    #[serde(default)]
    pub dialogues: BTreeMap<FormKey, Dialogue>,
    /// The plugin's check, hacking and lock-picking settings.
    #[serde(default)]
    pub settings: CheckSettings,
    /// Messages scripts show.
    #[serde(default)]
    pub messages: BTreeMap<SimId, MessageBox>,
    /// Pip-Boy quest groups ([`crate::quest`]), by quest.
    #[serde(default)]
    pub journal: BTreeMap<SimId, Journal>,
    /// Enable-group children by map ([`crate::state`], spec 8.3), sorted.
    #[serde(default)]
    pub state: BTreeMap<String, Vec<StateChild>>,
    /// The groups each script enables or disables (spec 8.3: the calling
    /// program applies them at once), by script.
    #[serde(default)]
    pub group_users: BTreeMap<SimId, Vec<SimId>>,
    /// Terminal programs ([`crate::terminals`]), by terminal base.
    #[serde(default)]
    pub terminal_programs: BTreeMap<SimId, TerminalProgram>,
    /// Locks of doors and containers, by reference.
    #[serde(default)]
    pub locks: BTreeMap<FormKey, Lock>,
    /// Holodisks, by note.
    #[serde(default)]
    pub holodisks: BTreeMap<SimId, Holodisk>,
    /// How actors run their packages ([`crate::packages`]), by base.
    #[serde(default)]
    pub runs: BTreeMap<FormKey, ActorRun>,
    /// The team factions in team order (the lowering numbers them from
    /// 100, spec 7.5).
    #[serde(default)]
    pub teams: Vec<FormKey>,
    /// The linked reference (`XLKR`) of each placed reference whose code
    /// reads it (`GetLinkedRef`, a condition run on the linked reference),
    /// by reference ([`crate::actor_state`]). Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub linked: BTreeMap<FormKey, FormKey>,
    /// The endgame slides ([`crate::ending`]). Left out when empty.
    #[serde(default, skip_serializing_if = "crate::ending::Endings::is_empty")]
    pub endings: crate::ending::Endings,
    /// Each leveled item list an item call names (`AddItem`,
    /// `RemoveItem`, `GetItemCount`, ...), resolved to concrete items and
    /// counts by [`crate::items::resolve_leveled`]. Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub leveled: BTreeMap<FormKey, Vec<(FormKey, i32)>>,
    /// Reputation scales, runtime factions, the player's faction and the
    /// leveled actor lists spawns name ([`crate::runtime_state`]). Left out
    /// when empty.
    #[serde(
        default,
        skip_serializing_if = "crate::runtime_state::RuntimeState::is_empty"
    )]
    pub runtime: crate::runtime_state::RuntimeState,
    /// The items whose script has an `OnAdd`, `OnEquip` or `OnUnequip`
    /// block, by item base, with that script ([`crate::item_events`]): the
    /// placed items' and the ones the slice's code names. Left out when
    /// empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub item_scripts: BTreeMap<FormKey, SimId>,
    /// The exit grid hexes on its own map of each teleport door a script
    /// activates (another script's `X.Activate`, or the door's own script
    /// outside an `OnActivate` block), by door reference
    /// ([`crate::actor_state`]): a scripted activation by the player puts
    /// the player onto one, which takes the player through the door. Left
    /// out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_exits: BTreeMap<FormKey, Vec<HexAt>>,
    /// The placed furniture references (base `FURN`) whose script has an
    /// `OnActivate` block, when some code reads `GetSitting`
    /// ([`crate::actor_state`]): the player sits on one when its default
    /// action runs (`codegen::activation`, the sitting model). Left out
    /// when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub furniture: BTreeSet<FormKey>,
    /// Each speaker's scripted conversations (`crate::conversation`), by
    /// base: its dialogue packages' first, in package order, then the
    /// requests scripts make with `StartConversation`. Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conversations: BTreeMap<FormKey, Vec<crate::ir::Conversation>>,
    /// Runtime form-list and leveled-list injection state
    /// ([`crate::list_injection`]): startup no-op records, dynamic
    /// `AddFormToFormList` membership flags, and `AddItemToLeveledList`
    /// triggers and per-map container restocks. Left out when empty.
    #[serde(
        default,
        skip_serializing_if = "crate::list_injection::ListInjection::is_empty"
    )]
    pub list_injection: crate::list_injection::ListInjection,
}

impl Module {
    /// The globals in allocation order (spec 10.2): by purpose, then by id.
    pub fn globals_in_allocation_order(&self) -> Vec<&Global> {
        let mut out: Vec<&Global> = self.globals.values().collect();
        out.sort_by(|a, b| (a.purpose, &a.id).cmp(&(b.purpose, &b.id)));
        out
    }

    /// The module as pretty JSON with a final newline: the snapshot form.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self)
            .unwrap_or_else(|e| unreachable!("the IR always serialises: {e}"));
        text.push('\n');
        text
    }
}

/// What a placed object is, as the placement index says (contracts 11.2,
/// `PlacedKind`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PlacedKind {
    /// A critter.
    Critter,
    /// A door.
    Door,
    /// A container.
    Container,
    /// An item.
    Item,
    /// A terminal.
    Terminal,
    /// Scenery the caller names.
    #[default]
    Scenery,
}

/// One placed reference of the slice, as the map stage placed it: a plain
/// copy of the placement index's `PlacedRef` fields that the build and the
/// lowering read (contracts 11.2). The `sim` stage fills it; `transpile`
/// does not depend on `mojave-convert`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct PlacedObject {
    /// The map's stem.
    pub map: String,
    /// The map's number in the layer.
    pub map_number: u32,
    /// Elevation 0 to 2.
    pub elevation: u8,
    /// Hex 0 to 39,999.
    pub hex: u32,
    /// What it is.
    pub kind: PlacedKind,
    /// The object's id in the written map, when one was found.
    pub object_id: Option<u32>,
    /// The object's PID, when one was found.
    pub pid: Option<u32>,
    /// The source reference; absent in a reconstructed index.
    pub reference: Option<FormKey>,
    /// The base record.
    pub base: Option<FormKey>,
    /// The written object carries the hidden flag.
    pub hidden: bool,
    // ---- schema 2 of the placement index (tasks T5, T6; the `sim` stage
    // fills them, absent means unknown)
    /// The enable group (index field `group`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<PlacedGroup>,
    /// The lock (index field `lock`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<PlacedLock>,
    /// The linked reference (index field `linked_ref`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_ref: Option<FormKey>,
    /// The catalogue marks the critter hostile (index field `hostile`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hostile: bool,
    /// A presence copy of this reference (index field `presence_of`):
    /// `reference` is then the copied actor's reference itself (the
    /// `sim` stage strips the index's `@<stem>` suffix).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub presence: bool,
    /// A marker the map stage does not place (`XMarker`,
    /// `XMarkerHeading`; index reason `skipped`): no object, `hex` and
    /// `elevation` are where it would stand. Spec 5.8: it needs no slot;
    /// package locations and `MoveTo` use its hex as a constant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marker: bool,
    /// A trigger volume (the index's `triggers`, contracts 11.2
    /// `TriggerRef`): no object stands for it (`marker` is set too), and
    /// its script's `OnTrigger`, `OnTriggerEnter` and `OnTriggerLeave`
    /// blocks run from a spatial script at `hex` covering this hex radius
    /// (spec 5.7, [`crate::numbering::ProgramKey::Trigger`]). `hidden` is
    /// the source's initially disabled flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<u32>,
}

/// An enable group as the placement index states it (schema 2 `group`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlacedGroup {
    /// The group's root (its state).
    pub root: FormKey,
    /// Enabled when the root is disabled.
    pub opposite: bool,
    /// Starts enabled.
    pub initially_enabled: bool,
}

/// A lock as the placement index states it (schema 2 `lock`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlacedLock {
    /// The written object carries the lock bit.
    pub locked: bool,
    /// The source's lock level, as stored (255 key only).
    pub level: u8,
    /// The key's base form.
    pub key: Option<FormKey>,
    /// The converted key item's PID (index field `key_pid`); absent when
    /// the key did not convert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_pid: Option<u32>,
}

/// The walkable hexes of one map and elevation (spec 7.3): the map
/// stage's walkable mask, which sandbox candidates are sampled from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WalkMask {
    /// Elevation 0 to 2.
    pub elevation: u8,
    /// The walkable hexes, sorted.
    pub hexes: Vec<u32>,
}

/// The placed objects of the slice, sorted. [`crate::build`] reads the
/// set of references and their maps; the lowering (task T8) reads hexes,
/// PIDs and object ids.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Placement {
    /// The objects, sorted (map, elevation, object id, hex, reference).
    pub objects: Vec<PlacedObject>,
    /// A lookup of [`Self::of_reference`], built on first use: no part of
    /// the value (ignored by equality, cloning and serialisation).
    #[serde(skip)]
    by_reference: ReferenceIndex,
}

/// The positions of each reference's objects in [`Placement::objects`],
/// with the length and buffer address of the list they were taken from:
/// a list that grew, shrank, moved or was sorted since is indexed again.
/// (A reference rewritten in place is not seen; nothing does that once a
/// placement is built.)
#[derive(Debug, Default)]
struct ReferenceIndex(std::sync::RwLock<Option<ReferenceTable>>);

#[derive(Debug)]
struct ReferenceTable {
    len: usize,
    at: usize,
    positions: BTreeMap<FormKey, Vec<usize>>,
}

impl Clone for ReferenceIndex {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for ReferenceIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ReferenceIndex {}

impl Placement {
    /// A placement of these objects.
    pub fn new(objects: Vec<PlacedObject>) -> Self {
        Self {
            objects,
            by_reference: ReferenceIndex::default(),
        }
    }

    /// Sorts the objects into the index's order.
    pub fn sort(&mut self) {
        self.by_reference = ReferenceIndex::default();
        self.objects.sort_by(|a, b| {
            (
                &a.map,
                a.elevation,
                a.object_id.is_none(),
                a.object_id,
                a.hex,
                &a.reference,
            )
                .cmp(&(
                    &b.map,
                    b.elevation,
                    b.object_id.is_none(),
                    b.object_id,
                    b.hex,
                    &b.reference,
                ))
        });
    }

    /// The objects of one reference, in order. Looked up in an index built
    /// on first use, so a whole-world layer's tens of thousands of objects
    /// are not scanned for every reference.
    pub fn of_reference<'a>(
        &'a self,
        reference: &'a FormKey,
    ) -> impl Iterator<Item = &'a PlacedObject> {
        let (len, at) = (self.objects.len(), self.objects.as_ptr() as usize);
        let fresh =
            |t: &Option<ReferenceTable>| t.as_ref().is_some_and(|t| t.len == len && t.at == at);
        let lock = &self.by_reference.0;
        let stale = lock.read().map_or(true, |t| !fresh(&t));
        if stale
            && let Ok(mut table) = lock.write()
            && !fresh(&table)
        {
            let mut positions: BTreeMap<FormKey, Vec<usize>> = BTreeMap::new();
            for (i, o) in self.objects.iter().enumerate() {
                if let Some(r) = &o.reference {
                    positions.entry(r.clone()).or_default().push(i);
                }
            }
            *table = Some(ReferenceTable { len, at, positions });
        }
        let found: Vec<usize> = lock
            .read()
            .ok()
            .and_then(|t| t.as_ref().and_then(|t| t.positions.get(reference).cloned()))
            .unwrap_or_default();
        found.into_iter().map(move |i| &self.objects[i])
    }
}

/// The slice the build compiles: its name and what the map stage placed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SimSlice {
    /// The slice's name (recorded, nothing depends on it).
    pub name: String,
    /// The placed objects.
    pub placement: Placement,
    /// The walkable hexes, by map stem (task T6; the `sim` stage fills it
    /// from the map stage's walkable masks). Absent: sandbox locations get
    /// no candidates beyond their anchor, reported.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub walkable: BTreeMap<String, Vec<WalkMask>>,
    /// Hexes of the slice's teleport doors by destination map, for
    /// presence copies that leave while watched (spec 7.6), by map stem:
    /// `(door reference, hex, destination map stem)`. May be empty. A
    /// town-map hub's exit is listed with the door key
    /// `hub:<crossing label or door reference>` (`packages::HUB_EXIT_PREFIX`)
    /// and the map it crosses to, one entry per grid hex: a package whose
    /// place is on that map ends there (`packages` notes, "Hubs").
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exits: BTreeMap<String, Vec<(FormKey, HexAt, String)>>,
    /// The exit grid hexes of each teleport door of [`Self::exits`], by
    /// map stem: `(door reference, grid hex)`, the grids in the order the
    /// map stage wrote them. What a door's default action for the player
    /// moves the player onto (`Module::door_exits`). May be empty: the
    /// door's own hex is taken.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_grids: BTreeMap<String, Vec<(FormKey, HexAt)>>,
}

/// The `[sim]` table of `foundry.toml`: build options. Every default is an
/// owner decision of spec 13 where one applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// sfall mode (owner decision 6: off). The front end only records it;
    /// code generation must not emit sfall words when it is off.
    pub sfall: bool,
    /// Hello barks (owner decision 14: off).
    pub hello_barks: bool,
    /// Follow quests named by quest scripts and stage scripts, to this
    /// many levels beyond the quests the slice's own code names.
    pub quest_depth: u32,
    /// Factions, by editor id (case does not matter), each of which forms
    /// one team of all its members (spec 7.5, owner decision 11 as refined
    /// on 2026-11-26: the town's own faction): checked in this order
    /// before the default rule, the first the actor is a member of naming
    /// its team. Empty by default: every team follows the default rule.
    pub team_factions: Vec<String>,
    /// Source units per hex of the layer's maps (the map stage's
    /// `units_per_hex` readability dial): package radii and `GetDistance`
    /// convert at it. `None` (the default, left out of the table): 70.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units_per_hex: Option<f64>,
    /// Source units per hex of each map that has its own (a layer whose
    /// maps are spread differently, by map stem): a package's radius on that
    /// map converts at it. Maps not listed take [`SimConfig::units_per_hex`].
    /// Default empty (left out of the table).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub units_per_hex_maps: BTreeMap<String, f64>,
}

impl SimConfig {
    /// [`SimConfig::units_per_hex`], 70 when unset.
    pub fn units_per_hex_or_default(&self) -> f64 {
        self.units_per_hex
            .filter(|u| u.is_finite() && *u > 0.0)
            .unwrap_or(f64::from(crate::packages::UNITS_PER_HEX))
    }

    /// The units per hex of map `stem`: its own
    /// ([`SimConfig::units_per_hex_maps`]), else
    /// [`SimConfig::units_per_hex_or_default`].
    pub fn units_per_hex_on(&self, stem: &str) -> f64 {
        self.units_per_hex_maps
            .get(stem)
            .copied()
            .filter(|u| u.is_finite() && *u > 0.0)
            .unwrap_or_else(|| self.units_per_hex_or_default())
    }
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            sfall: false,
            hello_barks: false,
            quest_depth: 1,
            team_factions: Vec::new(),
            units_per_hex: None,
            units_per_hex_maps: BTreeMap::new(),
        }
    }
}

/// The base copies of spec 10.1, read from the layer: each file's text, or
/// `None` when the layer has none. Read by the lowering (task T8).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BaseFiles {
    /// `scripts/scripts.lst`.
    pub scripts_lst: Option<String>,
    /// `data/vault13.gam`.
    pub vault13_gam: Option<String>,
    /// `data/quests.txt`.
    pub quests_txt: Option<String>,
    /// `data/holodisk.txt`.
    pub holodisk_txt: Option<String>,
    /// `text/english/game/quests.msg`.
    pub quests_msg: Option<String>,
    /// `text/english/game/pipboy.msg`.
    pub pipboy_msg: Option<String>,
    /// `text/english/game/map.msg`.
    pub map_msg: Option<String>,
}

/// What the lowering (task T8) produces: every file of spec 10.1 that the
/// layer gains, by its path in the layer, sorted, and the report's lines.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Lowered {
    /// Layer path (`scripts/md000001.int`, `data/vault13.gam`, ...) to
    /// bytes.
    pub files: BTreeMap<String, Vec<u8>>,
    /// What the lowering found.
    pub diagnostics: Vec<Diag>,
}

#[cfg(test)]
mod spacing_tests {
    use super::*;

    #[test]
    fn a_map_with_its_own_spacing_converts_at_it() {
        let mut config = SimConfig {
            units_per_hex: Some(64.0),
            ..SimConfig::default()
        };
        config.units_per_hex_maps.insert("store".into(), 56.0);
        assert_eq!(config.units_per_hex_on("store"), 56.0);
        assert_eq!(config.units_per_hex_on("park"), 64.0);
        assert_eq!(SimConfig::default().units_per_hex_on("any"), 70.0);
    }
}
