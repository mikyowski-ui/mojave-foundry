//! The placement index: `map-placements.json`, written beside
//! `map-report.md` (not inside the layer), the one file the simulation
//! stage needs to find, on the written maps, the references the source
//! plugins talk about (`docs/simulation-layer-spec.md`, section 10.4).
//!
//! # Schema (version 2)
//!
//! ```text
//! { schema_version, origin ("stage" | "reconstructed"), layer, game,
//!   maps:     [ { stem, file, number } ],
//!   placed:   [ PlacedRef ],
//!   unplaced: [ UnplacedRef ],
//!   triggers: [ TriggerRef ],
//!   notes:    [ text ] }
//! ```
//!
//! A [`PlacedRef`] is one reference that became an object of a written
//! map: its `map` (stem), `map_number`, `elevation`, `hex`, `object_id`
//! and `pid` as the map file has them (the builder returns the exact
//! reference-to-object map, `map_builder::BuiltMap::objects`; nothing is
//! guessed from positions); `kind` and `critter`; and, when the source is
//! known, the `reference` (form key), `editor_id`, `base`, `base_kind`
//! (record signature), `base_editor_id`, `enable_parent` (`reference`,
//! `opposite`), `group` (the enable group: its root, the opposite flag
//! multiplied along the chain, and whether the group starts enabled),
//! `initially_disabled` (the source's own flag), `hidden` (the written
//! object carries the hidden flag), `lock` (what the source locks, and
//! whether the written object is locked), `linked_ref` (`XLKR`), and for
//! critters `team`, `ai_packet`, `hostile` and, for a presence copy,
//! `presence_of`. A field the writer cannot know is left out of the JSON;
//! optional fields are omitted, never `null`.
//!
//! An [`UnplacedRef`] is a reference of a map's cells that is not on the
//! map, with the `reason` (`disabled`, `deleted`, `skipped`, `not_placed`)
//! and an optional `detail`: enable-parent state needs to know them too.
//!
//! A [`TriggerRef`] is a trigger volume (a primitive on an activator): no
//! object stands for it, the `sim` stage attaches a spatial script at its
//! `hex` with its `radius` (hexes) and `shape`, from the primitive the MIR
//! carries (`mir::Reference::primitive`, schema 3). The radius covers the
//! footprint whatever the shape; a box is not tested more exactly.
//!
//! Both lists hold the references the simulation can use: critters, doors,
//! containers, items and terminals, and any other reference that is an
//! enable parent or child, is linked (`XLKR`, either end), or that the
//! caller names (referenced by a script, a quest or a package). Plain
//! scenery is not listed. All lists are sorted, and nothing in the file
//! depends on the time, the host or a path, so two builds from the same
//! inputs are byte-identical.
//!
//! # Two ways to make it
//!
//! - [`write_for_stage`] is the map stage's call: it joins the stage's own
//!   references and the builder's exact object map with the objects read
//!   back from the written maps (`build`, a pure function of plain
//!   inputs). An id the map file does not bear out (a different hex or
//!   PID) is counted in the notes.
//! - [`reconstruct`] makes what it can from the written maps alone, for a
//!   run whose map stage did not write the file: no references, bases or
//!   enable parents, only positions, PIDs, object ids and the kinds the
//!   maps show (people get their reference back from `features/<stem>.json`
//!   where that file lists them).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vault_formats::GameProfile;
use vault_formats::map::{MapFile, ObjectDetail, ObjectState};
use vault_formats::mod_manifest::{MANIFEST, ModManifest};
use vault_formats::pro::{BasicFlags, LockFlags};
use vault_formats::pro_catalog::LocalPrototypeCatalog;
use vault_formats::vfs::{ByteSource, MemoryDir, MemoryMount};

/// The file's name, under the run's output directory.
pub const FILE_NAME: &str = "map-placements.json";

/// The schema version [`PlacementIndex::schema_version`] carries.
pub const SCHEMA_VERSION: u32 = 2;

/// A failure reading or writing the index or the maps it is made from.
#[derive(Debug, thiserror::Error)]
#[error("{what}: {message}")]
pub struct PlacementError {
    /// The file or step.
    pub what: String,
    /// What went wrong.
    pub message: String,
}

fn fail(what: impl Into<String>, message: impl ToString) -> PlacementError {
    PlacementError {
        what: what.into(),
        message: message.to_string(),
    }
}

/// What a placed reference is, for the simulation.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PlacedKind {
    /// An NPC or a creature.
    Critter,
    /// A door.
    Door,
    /// A container.
    Container,
    /// An item lying on the ground.
    Item,
    /// A terminal.
    Terminal,
    /// Anything else (listed only when it is an enable parent or child, or
    /// the caller names it).
    #[default]
    Scenery,
}

impl PlacedKind {
    /// Every kind, in report order.
    pub const ALL: [PlacedKind; 6] = [
        PlacedKind::Critter,
        PlacedKind::Door,
        PlacedKind::Container,
        PlacedKind::Item,
        PlacedKind::Terminal,
        PlacedKind::Scenery,
    ];

    /// The word used in reports and in the JSON.
    pub fn label(self) -> &'static str {
        match self {
            PlacedKind::Critter => "critter",
            PlacedKind::Door => "door",
            PlacedKind::Container => "container",
            PlacedKind::Item => "item",
            PlacedKind::Terminal => "terminal",
            PlacedKind::Scenery => "scenery",
        }
    }

    /// The kind a base record signature names; `None` for a signature the
    /// simulation has no special use for (statics, activators, lights).
    pub fn from_signature(signature: &str) -> Option<PlacedKind> {
        match signature {
            "NPC_" | "CREA" => Some(PlacedKind::Critter),
            "DOOR" => Some(PlacedKind::Door),
            "CONT" => Some(PlacedKind::Container),
            "TERM" => Some(PlacedKind::Terminal),
            "WEAP" | "ARMO" | "AMMO" | "MISC" | "ALCH" | "BOOK" | "KEYM" | "NOTE" | "CLOT"
            | "INGR" | "CHIP" | "CMNY" | "CCRD" | "CDCK" | "IMOD" | "RCPE" => {
                Some(PlacedKind::Item)
            }
            _ => None,
        }
    }
}

/// Where the index came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Written by the map stage, from its own records.
    #[default]
    Stage,
    /// Made from the written maps alone ([`reconstruct`]).
    Reconstructed,
}

/// One map of the layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapEntry {
    /// The file stem (`sdmart` for `maps/sdmart.map`).
    pub stem: String,
    /// `maps/<stem>.map`.
    pub file: String,
    /// The map's number in the layer's manifest.
    pub number: u32,
    /// The readability turn the map was built with, degrees clockwise
    /// seen from above (`world_yaw_deg`): its hexes are the turned world's.
    /// Left out for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_yaw_deg: Option<f64>,
    /// One district of a split source (`[[maps.districts]]`, contracts
    /// 12.3); left out for a map that is not one. The references of a split
    /// source that no district places (`unplaced`), its markers and its
    /// triggers are listed on the district owning them only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub district: Option<DistrictTag>,
    /// One pocket of a town-map hub (contracts 12.6); left out for a map
    /// that is not one. A hub exterior's references are listed only on the
    /// pocket owning their level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pocket: Option<PocketTag>,
    /// The town-map hub an interior belongs to; left out for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
}

/// Which pocket of which town-map hub a map is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PocketTag {
    /// The hub's display name.
    pub hub: String,
    /// The source level the pocket holds, and how many pockets there are.
    pub level: u8,
    pub of: usize,
}

/// Which district of which split a map is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistrictTag {
    /// The split's name: the source map's stem.
    pub split: String,
    /// This district's index, from 0, of `of`.
    pub index: usize,
    pub of: usize,
}

impl Eq for MapEntry {}

impl Ord for MapEntry {
    /// By stem, file and number (then the turn, by its bits).
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.stem, &self.file, self.number)
            .cmp(&(&other.stem, &other.file, other.number))
            .then_with(|| {
                let bits = |v: Option<f64>| v.map(f64::to_bits);
                bits(self.world_yaw_deg).cmp(&bits(other.world_yaw_deg))
            })
    }
}

impl PartialOrd for MapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// An enable parent, as the source states it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnableParent {
    /// The parent reference's form key.
    pub reference: String,
    /// The child is enabled when the parent is disabled.
    pub opposite: bool,
}

/// The enable group a reference belongs to (spec 8.1): a parent with at
/// least one child, or a child; a chain is flattened to its root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInfo {
    /// The root's form key: the group's state is the root's.
    pub root: String,
    /// The opposite flags multiplied along the chain to the root: the
    /// reference is enabled when the root is disabled.
    #[serde(default, skip_serializing_if = "is_false")]
    pub opposite: bool,
    /// Whether the reference starts enabled: the root's own flag, flipped
    /// by `opposite` for a child (a child follows its parent, not its own
    /// flag).
    pub initially_enabled: bool,
}

/// A lock on a door or container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockInfo {
    /// The written object carries the lock bit (the lock is written with
    /// the catalogue, `loot = true`).
    pub locked: bool,
    /// The source's lock level, as stored (0 very easy to 255 key only).
    pub level: u8,
    /// The key's base record (a form key), when the lock names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The Fallout 2 prototype id of the converted key item, when the
    /// items catalogue made one for `key`; left out when the lock names no
    /// key or the key is not in the layer (the note `keys_missing` counts
    /// those).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_pid: Option<u32>,
}

fn one() -> u32 {
    1
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A reference that became an object of a written map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedRef {
    /// The map's file stem.
    pub map: String,
    /// The map's number.
    pub map_number: u32,
    /// The elevation, 0 to 2.
    pub elevation: u8,
    /// The hex, 0 to 39,999.
    pub hex: i32,
    /// The object's id in the written map; absent when no object was found
    /// (the note says how many).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<u32>,
    /// The object's PID, from the same object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// What it is.
    pub kind: PlacedKind,
    /// Whether it is a critter.
    pub critter: bool,
    /// How many objects the reference became (a landmark is several
    /// pieces, ammunition several packs); the entry describes the first.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub pieces: u32,
    /// Every object id of a reference that became several objects, the
    /// first included, in write order; left out for one object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub piece_ids: Vec<u32>,
    /// The further objects of a thing that is no item, container or person,
    /// where they stand: its other pieces, and the hexes it closes
    /// (contracts 14.82). A script shows and hides them with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<transpile::ir::PlacedPart>,
    /// It closes a way, and opens and shuts when it is activated.
    #[serde(default, skip_serializing_if = "is_false")]
    pub opens: bool,
    /// Only a script moves it, by its animation.
    #[serde(default, skip_serializing_if = "is_false")]
    pub played: bool,
    /// The reference's form key, as the MIR names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The reference's editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    /// The base record's form key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The base record's signature (`DOOR`, `NPC_`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_kind: Option<String>,
    /// The base record's editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_editor_id: Option<String>,
    /// The enable parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_parent: Option<EnableParent>,
    /// The enable group, for a parent or a child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupInfo>,
    /// The source starts the reference disabled (its own flag).
    #[serde(default, skip_serializing_if = "is_false")]
    pub initially_disabled: bool,
    /// The written object carries the hidden flag.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// The source's lock, on a door or container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<LockInfo>,
    /// The linked reference (`XLKR`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_ref: Option<String>,
    /// A critter's team in the written map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<i32>,
    /// A critter's AI packet number in the written map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_packet: Option<i32>,
    /// The catalogue marks the critter hostile (its packet is the hostile
    /// packet).
    #[serde(default, skip_serializing_if = "is_false")]
    pub hostile: bool,
    /// A critter written dead from the start, a body (contracts 14.88).
    #[serde(default, skip_serializing_if = "is_false")]
    pub body: bool,
    /// A presence copy (spec 7.6): the reference of the actor it copies.
    /// Its `reference` is that one, `@`, and the map's stem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_of: Option<String>,
    /// A mine the world laid: what it does (contracts 14.112).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<transpile::ir::PlacedMine>,
    /// What a merchant on a round from town to town carries: the PIDs that
    /// each of his copies shares with the others (contracts 14.182).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goods: Vec<u32>,
}

/// Why a reference of a map's cells is not on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnplacedReason {
    /// It starts disabled and the stage left it out.
    Disabled,
    /// The winning plugin deleted it.
    Deleted,
    /// The stage names a reason (a critter without art, say): see `detail`.
    Skipped,
    /// It is in the map's cells and nowhere on the map: pruned by the
    /// declutter pass, off the level, outside the window's budget, or not
    /// a thing the stage places (items with loot off).
    NotPlaced,
    /// A person or creature of a cell or worldspace that has a map, past the
    /// edge of every window: `detail` names the nearest and how far it is.
    OutsideWindow,
    /// A person or creature whose cell or worldspace has no map.
    NoMap,
}

impl UnplacedReason {
    /// Every reason, in report order.
    pub const ALL: [UnplacedReason; 6] = [
        UnplacedReason::Disabled,
        UnplacedReason::Deleted,
        UnplacedReason::Skipped,
        UnplacedReason::NotPlaced,
        UnplacedReason::OutsideWindow,
        UnplacedReason::NoMap,
    ];

    /// The word used in reports and in the JSON.
    pub fn label(self) -> &'static str {
        match self {
            UnplacedReason::Disabled => "disabled",
            UnplacedReason::Deleted => "deleted",
            UnplacedReason::Skipped => "skipped",
            UnplacedReason::NotPlaced => "not_placed",
            UnplacedReason::OutsideWindow => "outside_window",
            UnplacedReason::NoMap => "no_map",
        }
    }
}

/// A reference of a map's cells that is not on the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnplacedRef {
    /// The map whose cells hold it (file stem); empty for a person no map's
    /// window reaches ([`missing_people`]).
    pub map: String,
    /// The reference's form key.
    pub reference: String,
    /// What it is.
    pub kind: PlacedKind,
    /// The reference's editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    /// The base record's form key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The base record's signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_kind: Option<String>,
    /// The base record's editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_editor_id: Option<String>,
    /// The enable parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_parent: Option<EnableParent>,
    /// The enable group, for a parent or a child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupInfo>,
    /// The source starts the reference disabled.
    #[serde(default, skip_serializing_if = "is_false")]
    pub initially_disabled: bool,
    /// The source's lock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<LockInfo>,
    /// The linked reference (`XLKR`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_ref: Option<String>,
    /// Why.
    pub reason: UnplacedReason,
    /// The stage's own words, when it gave a reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A trigger volume: a primitive on an activator. No object stands for it;
/// the `sim` stage attaches a spatial script there (spec 5.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerRef {
    /// The map holding the volume's cell (file stem) and its number.
    pub map: String,
    pub map_number: u32,
    /// The elevation, and the hex under the volume's centre.
    pub elevation: u8,
    pub hex: i32,
    /// The reference's form key.
    pub reference: String,
    /// `box` or `sphere`; absent when the reference has no primitive of
    /// either shape (a MIR written before schema 3 has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// The smallest hex radius around `hex` that covers the volume's
    /// footprint, with a corner off the map pulled in to the map's edge;
    /// absent without a box or sphere primitive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<u32>,
    /// A box's sides over the hexes ([`transpile::ir::TriggerBox`]): the
    /// hexes within `radius` the box itself covers.
    #[serde(default, rename = "box", skip_serializing_if = "Option::is_none")]
    pub sides: Option<transpile::ir::TriggerBox>,
    /// The people placed on a hex the box covers who stand outside it in the
    /// source (contracts 14.54), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside: Vec<String>,
    /// The arrival hexes, on its elevation, whose traveller passes the volume
    /// in the source and not here (contracts 14.109), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passed: Vec<i32>,
    /// The elevations people stand in it on in the source, each with its
    /// hexes, when there are several: it fires on `elevation` alone
    /// (contracts 14.192).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub storeys: Vec<(u8, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_editor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_parent: Option<EnableParent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupInfo>,
    /// The linked reference (`XLKR`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_ref: Option<String>,
}

/// Where a [`MarkerRef`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerSource {
    /// A reference of the map's own cells that is not on the map (the
    /// slicer skips markers, declutter prunes, a static is left out): the
    /// index lists it in `unplaced` too.
    Cell,
    /// A reference of a cell outside the maps' cells, named as a package's
    /// location or target, whose position lies on the map's window.
    Outside,
}

/// A position with no object (task T9): where a reference would stand on
/// a map, projected with the map stage's own world-to-hex projection
/// (`map_builder::walk::Frame::hex_of_source`), on the elevation whose
/// run holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerRef {
    /// The map's stem and number.
    pub map: String,
    pub map_number: u32,
    /// The elevation and the hex.
    pub elevation: u8,
    pub hex: i32,
    /// The reference's form key.
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_editor_id: Option<String>,
    /// In the map's cells or outside them.
    pub source: MarkerSource,
}

/// A projected position the map stage hands [`write_for_stage`]: a
/// reference, its elevation and hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerSpot {
    /// The reference's form key.
    pub reference: String,
    pub elevation: u8,
    pub hex: i32,
}

/// A reference outside the maps' cells, as [`outside_markers`] finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideSpot {
    /// Where it projects.
    pub spot: MarkerSpot,
    /// Its base form key and signature, from the MIR.
    pub base: Option<String>,
    pub base_kind: Option<String>,
}

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlacementIndex {
    /// [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Who made it.
    pub origin: Origin,
    /// The layer's name, from its manifest.
    pub layer: String,
    /// The source game, as `mir::GameVariant::id` names it (`fallout3`).
    pub game: String,
    /// The readability turn of the start map (the first), degrees
    /// clockwise seen from above, when any map was built turned
    /// (`MapEntry::world_yaw_deg` gives each map's): its hexes are those of
    /// the turned world. Left out when no map is turned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_yaw_deg: Option<f64>,
    /// The layer's maps, by number.
    pub maps: Vec<MapEntry>,
    /// The references on the maps, by map, elevation and object id.
    pub placed: Vec<PlacedRef>,
    /// The references of the maps' cells that are not on them.
    pub unplaced: Vec<UnplacedRef>,
    /// The trigger volumes of the maps' cells.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<TriggerRef>,
    /// Positions with no object (task T9): markers and other scenery the
    /// stage does not place, and references outside the maps' cells that
    /// a package names, each with the hex and elevation it would stand
    /// on. An optional addition to schema 2 (absent in a file written
    /// before it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<MarkerRef>,
    /// Things worth knowing about how it was made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl PlacementIndex {
    /// The file's text: pretty JSON and a final newline.
    pub fn to_text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Parses the file's text and checks its schema version.
    pub fn from_text(text: &str) -> Result<Self, PlacementError> {
        let index: PlacementIndex = serde_json::from_str(text).map_err(|e| fail(FILE_NAME, e))?;
        if index.schema_version != SCHEMA_VERSION {
            return Err(fail(
                FILE_NAME,
                format!(
                    "schema version {} where this build reads {SCHEMA_VERSION}; run the map \
                     stage again",
                    index.schema_version
                ),
            ));
        }
        Ok(index)
    }

    /// The map entry for a stem.
    pub fn map(&self, stem: &str) -> Option<&MapEntry> {
        self.maps.iter().find(|m| m.stem == stem)
    }

    fn sort(&mut self) {
        self.maps.sort();
        self.placed.sort_by(|a, b| {
            (
                &a.map,
                a.elevation,
                a.object_id.unwrap_or(u32::MAX),
                a.hex,
                &a.reference,
            )
                .cmp(&(
                    &b.map,
                    b.elevation,
                    b.object_id.unwrap_or(u32::MAX),
                    b.hex,
                    &b.reference,
                ))
        });
        self.unplaced
            .sort_by(|a, b| (&a.map, &a.reference).cmp(&(&b.map, &b.reference)));
        self.triggers.sort_by(|a, b| {
            (&a.map, a.elevation, a.hex, &a.reference).cmp(&(
                &b.map,
                b.elevation,
                b.hex,
                &b.reference,
            ))
        });
        self.markers.sort_by(|a, b| {
            (&a.map, a.elevation, a.hex, &a.reference).cmp(&(
                &b.map,
                b.elevation,
                b.hex,
                &b.reference,
            ))
        });
    }
}

/// Writes `<out>/map-placements.json`; returns its path.
pub fn write(out: &Path, index: &PlacementIndex) -> Result<PathBuf, PlacementError> {
    let path = out.join(FILE_NAME);
    std::fs::write(&path, index.to_text()).map_err(|e| fail(FILE_NAME, e))?;
    Ok(path)
}

/// Reads `<out>/map-placements.json`; `None` when there is none.
pub fn read(out: &Path) -> Result<Option<PlacementIndex>, PlacementError> {
    let path = out.join(FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| fail(FILE_NAME, e))?;
    PlacementIndex::from_text(&text).map(Some)
}

// ---- Enable groups -----------------------------------------------------------

/// What [`group_members`] needs to know about one reference.
#[derive(Debug, Clone, Copy)]
pub struct GroupSource<'a> {
    /// The reference's form key.
    pub form: &'a str,
    /// Its enable parent's form key and the opposite flag.
    pub parent: Option<(&'a str, bool)>,
    /// The reference's own initially-disabled flag.
    pub own_disabled: bool,
}

/// A member of an enable group (spec 8.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The root of its chain (a parent that is not itself a child, or one
    /// outside the references given).
    pub root: String,
    /// The opposite flags multiplied along the chain.
    pub opposite: bool,
    /// The reference has an enable parent.
    pub has_parent: bool,
    /// Whether it starts disabled: for a child, its parent's state flipped
    /// by the opposite flag (a child follows its parent; its own flag is
    /// not read), for a parent its own flag. A parent outside the
    /// references given counts as enabled.
    pub starts_disabled: bool,
}

/// The enable groups among `refs`: every reference with an enable parent,
/// and every reference that is some reference's parent. A chain is
/// flattened to its root; a cycle is cut (its members count as enabled).
pub fn group_members(refs: &[GroupSource<'_>]) -> BTreeMap<String, Member> {
    const DEPTH: usize = 64;
    let by: BTreeMap<&str, &GroupSource<'_>> = refs.iter().map(|r| (r.form, r)).collect();
    let parents: BTreeSet<&str> = refs
        .iter()
        .filter_map(|r| r.parent.map(|(parent, _)| parent))
        .collect();
    let enabled = |form: &str| -> bool {
        let mut flips = false;
        let mut current = form;
        for _ in 0..DEPTH {
            let Some(r) = by.get(current) else {
                return !flips;
            };
            match r.parent {
                Some((parent, opposite)) => {
                    flips ^= opposite;
                    current = parent;
                }
                None => return !r.own_disabled ^ flips,
            }
        }
        true
    };
    let mut out = BTreeMap::new();
    for r in refs {
        let has_parent = r.parent.is_some();
        if !has_parent && !parents.contains(r.form) {
            continue;
        }
        let mut opposite = false;
        let mut root = r.form;
        for _ in 0..DEPTH {
            let Some((parent, o)) = by.get(root).and_then(|r| r.parent) else {
                break;
            };
            opposite ^= o;
            root = parent;
        }
        out.insert(
            r.form.to_owned(),
            Member {
                root: root.to_owned(),
                opposite,
                has_parent,
                starts_disabled: !enabled(r.form),
            },
        );
    }
    out
}

fn group_info(member: &Member) -> GroupInfo {
    GroupInfo {
        root: member.root.clone(),
        opposite: member.opposite,
        initially_enabled: !member.starts_disabled,
    }
}

// ---- The pure builder ----------------------------------------------------

/// What the join needs to know about a reference of a map's cells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceRef {
    /// The reference's form key.
    pub reference: String,
    /// Its editor id.
    pub editor_id: Option<String>,
    /// The base's form key.
    pub base: Option<String>,
    /// The base's signature.
    pub base_kind: Option<String>,
    /// The base's editor id.
    pub base_editor_id: Option<String>,
    /// An NPC or a creature.
    pub critter: bool,
    /// The enable parent.
    pub enable_parent: Option<EnableParent>,
    /// Starts disabled.
    pub initially_disabled: bool,
    /// Deleted by the winning plugin.
    pub deleted: bool,
    /// The source's lock: level and key base.
    pub lock: Option<(u8, Option<String>)>,
    /// The linked reference (`XLKR`).
    pub linked_ref: Option<String>,
    /// A mine the world laid: what it does.
    pub mine: Option<transpile::ir::PlacedMine>,
}

/// One object a reference became, as the builder reports it
/// (`map_builder::ObjectRef`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectSpot {
    /// The reference (a presence copy's own key).
    pub reference: String,
    /// Its elevation.
    pub elevation: u8,
    /// The object id in the map file.
    pub id: u32,
    /// The hex and PID the builder wrote it with.
    pub hex: i32,
    pub pid: u32,
    /// A hex the reference closes (contracts 14.82).
    pub closes: Option<map_builder::closers::Closes>,
}

/// A trigger volume of a map, placed by the stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerSpot {
    /// The reference's form key.
    pub reference: String,
    pub elevation: u8,
    /// The hex under its centre.
    pub hex: i32,
    /// `box` or `sphere`, when known.
    pub shape: Option<String>,
    /// The hex radius that covers its footprint, when known.
    pub radius: Option<u32>,
    /// A box's sides over the hexes ([`project_box`]).
    pub sides: Option<transpile::ir::TriggerBox>,
    /// The references near a box that stand outside it in the source,
    /// sorted; the index keeps the people among them it covers.
    pub outside: Vec<String>,
    /// The arrival hexes of its elevation whose traveller passes it in the
    /// source (contracts 14.109), sorted.
    pub passed: Vec<i32>,
    /// The elevations people stand in it on, each with its hexes, when there
    /// are several (contracts 14.192).
    pub storeys: Vec<(u8, u32)>,
}

impl TriggerSpot {
    /// Whether it covers `hex` of its elevation.
    pub fn covers(&self, hex: i32) -> bool {
        vault_formats::HexGrid::lattice_distance(self.hex, hex).is_ok_and(|d| {
            d <= self
                .radius
                .map_or(0, |r| i32::try_from(r).unwrap_or(i32::MAX))
        }) && self.sides.as_ref().is_none_or(|sides| sides.covers(hex))
    }
}

/// One top-level object of a written map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenObject {
    /// Its elevation.
    pub elevation: u8,
    /// Its hex.
    pub hex: i32,
    /// The object id in the map file.
    pub id: u32,
    /// Its PID.
    pub pid: u32,
    /// A critter (PID category 1).
    pub critter: bool,
    /// A door.
    pub door: bool,
    /// An exit grid.
    pub exit_grid: bool,
    /// An item-category object with an inventory or room for one.
    pub holds_items: bool,
    /// The hidden flag is set.
    pub hidden: bool,
    /// The lock bit is set (a door's state word, a container's item word).
    pub locked: bool,
    /// A critter's team.
    pub team: Option<i32>,
    /// A critter's AI packet.
    pub ai_packet: Option<i32>,
    /// A critter with the engine's dead bit.
    pub body: bool,
    /// The PIDs of what a critter carries, each once.
    pub goods: Vec<u32>,
}

/// Everything [`build`] needs about one map.
#[derive(Debug, Clone)]
pub struct MapInput<'a> {
    /// The file stem.
    pub stem: &'a str,
    /// The map's number.
    pub number: u32,
    /// Every reference of the map's cells the stage considered.
    pub references: &'a [SourceRef],
    /// What the builder made of the stage's placements and critters, in
    /// write order.
    pub objects: &'a [ObjectSpot],
    /// References the stage skipped and its reason for each.
    pub skipped: &'a [(String, String)],
    /// The objects of the written map.
    pub written: &'a [WrittenObject],
    /// Presence copies on this map: the copy's reference and the original's.
    pub copies: &'a [(String, String)],
    /// The map's trigger volumes.
    pub triggers: &'a [TriggerSpot],
    /// Critter references the catalogue marks hostile.
    pub hostile: &'a BTreeSet<String>,
    /// The PID of each key item the layer holds, by the key's base form
    /// key ([`key_pids_of`]).
    pub key_pids: &'a BTreeMap<String, u32>,
}

fn kind_of(base_kind: Option<&str>, critter: bool, written: Option<&WrittenObject>) -> PlacedKind {
    if critter {
        return PlacedKind::Critter;
    }
    if let Some(kind) = base_kind.and_then(PlacedKind::from_signature) {
        return kind;
    }
    match written {
        Some(w) if w.critter => PlacedKind::Critter,
        Some(w) if w.door => PlacedKind::Door,
        Some(w) if w.pid >> 24 == 0 && w.holds_items => PlacedKind::Container,
        Some(w) if w.pid >> 24 == 0 => PlacedKind::Item,
        _ => PlacedKind::Scenery,
    }
}

/// Builds the index from plain inputs.
///
/// `referenced` names references that are listed whatever their kind
/// (those a script, quest or package points at: `mir::Records::referenced_refs`).
///
/// Each reference's objects are the builder's exact list: the first gives
/// the entry's `object_id`, `pid` and `hex` (read from `written`, which
/// must bear out the builder's hex and PID, else the notes count the
/// disagreement), the count its `pieces`. Presence copies are placed
/// entries of their own, described as their original with the
/// original's enable and lock data left off.
pub fn build(
    layer: &str,
    game: &str,
    maps: &[MapInput<'_>],
    referenced: &BTreeSet<String>,
) -> PlacementIndex {
    build_with_ancestors(layer, game, maps, referenced, &[])
}

/// Like [`build`], also supplying enable-parent ancestors resolved from
/// cells outside the layer's built maps so cross-cell enable groups keep
/// their true root and initial state.
pub fn build_with_ancestors(
    layer: &str,
    game: &str,
    maps: &[MapInput<'_>],
    referenced: &BTreeSet<String>,
    extra_parents: &[GroupSource<'_>],
) -> PlacementIndex {
    let all: BTreeMap<&str, &SourceRef> = maps
        .iter()
        .flat_map(|m| m.references.iter())
        .map(|r| (r.reference.as_str(), r))
        .collect();
    let mut group_sources: Vec<GroupSource<'_>> = all
        .values()
        .map(|r| GroupSource {
            form: &r.reference,
            parent: r
                .enable_parent
                .as_ref()
                .map(|p| (p.reference.as_str(), p.opposite)),
            own_disabled: r.initially_disabled,
        })
        .collect();
    for ancestor in extra_parents {
        if !all.contains_key(ancestor.form) {
            group_sources.push(*ancestor);
        }
    }
    let groups = group_members(&group_sources);
    let linked: BTreeSet<&str> = all
        .values()
        .filter_map(|r| r.linked_ref.as_deref())
        .collect();
    let relevant = |kind: PlacedKind, source: Option<&SourceRef>, reference: &str| {
        kind != PlacedKind::Scenery
            || groups.contains_key(reference)
            || source.is_some_and(|s| s.linked_ref.is_some())
            || linked.contains(reference)
            || referenced.contains(reference)
    };
    let lock_of = |source: Option<&SourceRef>,
                   written: Option<&WrittenObject>,
                   key_pids: &BTreeMap<String, u32>| {
        source
            .and_then(|s| s.lock.as_ref())
            .map(|(level, key)| LockInfo {
                locked: written.is_some_and(|w| w.locked),
                level: *level,
                key: key.clone(),
                key_pid: key.as_ref().and_then(|k| key_pids.get(k)).copied(),
            })
    };
    let mut index = PlacementIndex {
        schema_version: SCHEMA_VERSION,
        origin: Origin::Stage,
        layer: layer.to_owned(),
        game: game.to_owned(),
        world_yaw_deg: None,
        maps: Vec::new(),
        placed: Vec::new(),
        unplaced: Vec::new(),
        triggers: Vec::new(),
        markers: Vec::new(),
        notes: Vec::new(),
    };
    for map in maps {
        index.maps.push(MapEntry {
            stem: map.stem.to_owned(),
            file: format!("maps/{}.map", map.stem),
            number: map.number,
            world_yaw_deg: None,
            district: None,
            pocket: None,
            hub: None,
        });
        let sources: BTreeMap<&str, &SourceRef> = map
            .references
            .iter()
            .map(|r| (r.reference.as_str(), r))
            .collect();
        let copies: BTreeMap<&str, &str> = map
            .copies
            .iter()
            .map(|(copy, original)| (copy.as_str(), original.as_str()))
            .collect();
        // The first reason given for a reference.
        let mut skipped: BTreeMap<&str, &str> = BTreeMap::new();
        for (r, why) in map.skipped {
            skipped.entry(r.as_str()).or_insert(why.as_str());
        }
        let written: BTreeMap<(u8, u32), &WrittenObject> = map
            .written
            .iter()
            .map(|o| ((o.elevation, o.id), o))
            .collect();

        // The builder's objects, by reference, in write order.
        let mut order: Vec<&str> = Vec::new();
        let mut spots: BTreeMap<&str, Vec<&ObjectSpot>> = BTreeMap::new();
        for spot in map.objects {
            let list = spots.entry(spot.reference.as_str()).or_default();
            if list.is_empty() {
                order.push(spot.reference.as_str());
            }
            list.push(spot);
        }
        let mut unmatched = 0usize;
        let mut disagree = 0usize;
        let mut placed_refs: BTreeSet<&str> = BTreeSet::new();
        for reference in order {
            let list = &spots[reference];
            let first = list[0];
            let object = written.get(&(first.elevation, first.id)).copied();
            match object {
                None => unmatched += 1,
                Some(w) if w.hex != first.hex || w.pid != first.pid => disagree += 1,
                Some(_) => {}
            }
            let original = copies.get(reference).copied();
            let source = match original {
                Some(original) => all.get(original).copied(),
                None => sources
                    .get(reference)
                    .copied()
                    .or_else(|| all.get(reference).copied()),
            };
            let base_kind = source.and_then(|s| s.base_kind.as_deref());
            let critter = source.is_some_and(|s| s.critter) || object.is_some_and(|w| w.critter);
            let kind = kind_of(base_kind, critter, object);
            placed_refs.insert(reference);
            let closes = list.iter().any(|s| s.closes.is_some());
            if original.is_none() && !closes && !relevant(kind, source, reference) {
                continue;
            }
            // A copy is its original's twin, without the original's
            // enable, lock or link data.
            let own = original.is_none();
            index.placed.push(PlacedRef {
                map: map.stem.to_owned(),
                map_number: map.number,
                elevation: first.elevation,
                hex: object.map_or(first.hex, |o| o.hex),
                object_id: Some(first.id),
                pid: Some(object.map_or(first.pid, |o| o.pid)),
                kind,
                critter: kind == PlacedKind::Critter,
                pieces: list.len() as u32,
                piece_ids: if list.len() > 1 {
                    list.iter().map(|s| s.id).collect()
                } else {
                    Vec::new()
                },
                parts: if matches!(
                    kind,
                    PlacedKind::Critter | PlacedKind::Item | PlacedKind::Container
                ) && !closes
                {
                    Vec::new()
                } else {
                    let part = |s: &&ObjectSpot| transpile::ir::PlacedPart {
                        elevation: s.elevation,
                        hex: s.hex.max(0) as u32,
                        pid: s.pid,
                        out: s.closes.and_then(|c| c.out).map(|out| out.max(0) as u32),
                    };
                    list.iter().skip(1).map(part).collect()
                },
                opens: list.iter().any(|s| s.closes.is_some_and(|c| c.opens)),
                played: list.iter().any(|s| s.closes.is_some_and(|c| c.played)),
                reference: Some(reference.to_owned()),
                editor_id: source.and_then(|s| s.editor_id.clone()),
                base: source.and_then(|s| s.base.clone()),
                base_kind: source.and_then(|s| s.base_kind.clone()),
                base_editor_id: source.and_then(|s| s.base_editor_id.clone()),
                enable_parent: source.filter(|_| own).and_then(|s| s.enable_parent.clone()),
                group: source
                    .filter(|_| own)
                    .and_then(|s| groups.get(&s.reference))
                    .map(group_info),
                initially_disabled: own && source.is_some_and(|s| s.initially_disabled),
                hidden: object.is_some_and(|o| o.hidden),
                lock: lock_of(source.filter(|_| own), object, map.key_pids),
                linked_ref: source.filter(|_| own).and_then(|s| s.linked_ref.clone()),
                team: object.and_then(|o| o.team),
                ai_packet: object.and_then(|o| o.ai_packet),
                hostile: map.hostile.contains(reference),
                body: object.is_some_and(|o| o.body),
                presence_of: original.map(str::to_owned),
                mine: source.and_then(|s| s.mine.clone()),
                goods: Vec::new(),
            });
        }
        let keys_missing = index
            .placed
            .iter()
            .filter(|p| p.map == map.stem)
            .filter_map(|p| p.lock.as_ref())
            .filter(|l| l.key.is_some() && l.key_pid.is_none())
            .count();
        if keys_missing > 0 {
            index.notes.push(format!(
                "{}: keys_missing {keys_missing}: locks name a key item the layer does not hold",
                map.stem
            ));
        }
        if unmatched > 0 {
            index.notes.push(format!(
                "{}: {unmatched} references name an object id the written map does not hold",
                map.stem
            ));
        }
        if disagree > 0 {
            index.notes.push(format!(
                "{}: {disagree} references name an object whose hex or PID the written map \
                 does not bear out",
                map.stem
            ));
        }

        for source in map.references {
            if placed_refs.contains(source.reference.as_str()) {
                continue;
            }
            let kind = kind_of(source.base_kind.as_deref(), source.critter, None);
            if !relevant(kind, Some(source), &source.reference) {
                continue;
            }
            let (reason, detail) = if let Some(why) = skipped.get(source.reference.as_str()) {
                (UnplacedReason::Skipped, Some((*why).to_owned()))
            } else if source.deleted {
                (UnplacedReason::Deleted, None)
            } else if source.initially_disabled {
                (UnplacedReason::Disabled, None)
            } else {
                (UnplacedReason::NotPlaced, None)
            };
            index.unplaced.push(UnplacedRef {
                map: map.stem.to_owned(),
                reference: source.reference.clone(),
                kind,
                editor_id: source.editor_id.clone(),
                base: source.base.clone(),
                base_kind: source.base_kind.clone(),
                base_editor_id: source.base_editor_id.clone(),
                enable_parent: source.enable_parent.clone(),
                group: groups.get(&source.reference).map(group_info),
                initially_disabled: source.initially_disabled,
                lock: lock_of(Some(source), None, map.key_pids),
                linked_ref: source.linked_ref.clone(),
                reason,
                detail,
            });
        }

        for trigger in map.triggers {
            let source = sources.get(trigger.reference.as_str()).copied();
            index.triggers.push(TriggerRef {
                map: map.stem.to_owned(),
                map_number: map.number,
                elevation: trigger.elevation,
                hex: trigger.hex,
                reference: trigger.reference.clone(),
                shape: trigger.shape.clone(),
                radius: trigger.radius,
                sides: trigger.sides,
                outside: counted_in(trigger, &index.placed, map.stem),
                passed: trigger.passed.clone(),
                storeys: trigger.storeys.clone(),
                editor_id: source.and_then(|s| s.editor_id.clone()),
                base: source.and_then(|s| s.base.clone()),
                base_kind: source.and_then(|s| s.base_kind.clone()),
                base_editor_id: source.and_then(|s| s.base_editor_id.clone()),
                enable_parent: source.and_then(|s| s.enable_parent.clone()),
                group: groups.get(&trigger.reference).map(group_info),
                linked_ref: source.and_then(|s| s.linked_ref.clone()),
            });
        }
    }
    index.sort();
    index
}

// ---- Reading the written maps ---------------------------------------------

/// One map read back from a written layer.
#[derive(Debug, Clone)]
pub struct WrittenMap {
    /// The file stem.
    pub stem: String,
    /// The map's number in the manifest.
    pub number: u32,
    /// The top-level objects of every elevation, by elevation and file
    /// order (inventories are not listed).
    pub objects: Vec<WrittenObject>,
}

/// The layer's name and its maps, read from `layer_dir` (the folder
/// holding `vault-mod.toml`). Only the manifest, `maps/` and `proto/` are
/// read, never the art.
pub fn read_written_maps(layer_dir: &Path) -> Result<(String, Vec<WrittenMap>), PlacementError> {
    let manifest_path = layer_dir.join(MANIFEST);
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| fail(MANIFEST, e))?;
    let manifest = ModManifest::parse(&text).map_err(|e| fail(MANIFEST, e))?;

    let mut entries: Vec<(String, ByteSource)> = Vec::new();
    let mut stack = vec![layer_dir.join("proto")];
    while let Some(folder) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(layer_dir)
                .map_err(|_| fail("proto", "a file outside the layer folder"))?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = std::fs::read(&path).map_err(|e| fail(relative.clone(), e))?;
            let source = ByteSource::new(bytes).map_err(|e| fail(relative.clone(), e))?;
            entries.push((relative, source));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let tree = MemoryDir::new(entries).map_err(|e| fail("proto", e))?;
    let provider = MemoryMount {
        profile: GameProfile::Fallout2,
        loose: Some(tree),
        ..MemoryMount::default()
    }
    .mount()
    .map_err(|e| fail("proto", e))?;
    let catalog = LocalPrototypeCatalog::for_game(&provider, GameProfile::Fallout2);

    let mut maps = Vec::new();
    for registration in &manifest.maps {
        let path = format!("maps/{}", registration.file);
        let bytes = std::fs::read(layer_dir.join(&path)).map_err(|e| fail(path.clone(), e))?;
        let parsed = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2)
            .map_err(|e| fail(path.clone(), e))?;
        let mut objects = Vec::new();
        for (elevation, list) in parsed.objects.elevations.iter().enumerate() {
            for object in list {
                let Some(hex) = object.hex else { continue };
                let (door, exit_grid, locked, team, ai_packet) = match &object.state {
                    ObjectState::Critter(state) => {
                        (false, false, false, Some(state.team), Some(state.ai))
                    }
                    ObjectState::Other { word, detail } => (
                        matches!(detail, ObjectDetail::Door(_)),
                        matches!(detail, ObjectDetail::ExitGrid { .. }),
                        match detail {
                            ObjectDetail::Door(state) => state.0 & LockFlags::LOCKED.0 != 0,
                            _ => object.pid >> 24 == 0 && word & LockFlags::LOCKED.0 != 0,
                        },
                        None,
                        None,
                    ),
                };
                objects.push(WrittenObject {
                    elevation: elevation as u8,
                    hex,
                    id: object.id,
                    pid: object.pid,
                    critter: object.pid >> 24 == 1,
                    door,
                    exit_grid,
                    holds_items: object.pid >> 24 == 0
                        && (!object.inventory.is_empty() || object.inventory_capacity > 0),
                    hidden: object.flags.contains(BasicFlags::HIDDEN),
                    locked,
                    team,
                    ai_packet,
                    body: matches!(&object.state, ObjectState::Critter(state)
                        if state.results.0 & map_builder::DEAD != 0),
                    goods: match object.pid >> 24 {
                        1 => {
                            let held = object.inventory.iter().map(|e| e.object.pid);
                            held.collect::<BTreeSet<u32>>().into_iter().collect()
                        }
                        _ => Vec::new(),
                    },
                });
            }
        }
        let stem = registration
            .file
            .strip_suffix(".map")
            .unwrap_or(&registration.file)
            .to_owned();
        maps.push(WrittenMap {
            stem,
            number: registration.number,
            objects,
        });
    }
    Ok((manifest.name, maps))
}

// ---- The stage's call ------------------------------------------------------

/// What the stage changed on a reference before it reached the slicer
/// (`enable_groups`, `crate::map::apply_enable_groups`): the source's own
/// flag and enable parent, which the index keeps describing.
#[derive(Debug, Clone, PartialEq)]
pub struct Original {
    /// The reference's own initially-disabled flag.
    pub initially_disabled: bool,
    /// Its enable parent.
    pub enable_parent: Option<mir::EnableParentDoc>,
}

/// What the map stage holds for one map when it writes its output.
pub struct StageMap<'a> {
    /// The map's file stem (`MapRun::stem`; `SliceSpec::map_stem` on the
    /// one-map path).
    pub stem: &'a str,
    /// Every reference of the map's cells the stage considered
    /// (`plan.maps[m].references`, the scene's references on the one-map
    /// path), disabled and deleted ones included.
    pub references: &'a [mir::Reference],
    /// Every object the builder made of the map's placements and critters
    /// (`BuiltMap::objects`, `Built::objects`).
    pub objects: &'a [map_builder::ObjectRef],
    /// The critters the builder did not place (`BuildReport::skipped_critters`).
    pub skipped_critters: &'a [map_builder::SkippedCritter],
    /// References the stage itself left out, with its words: the slicer's
    /// skips (`Sliced::skipped`, every elevation's), the people the map
    /// stage did not hand to the builder (`map::PersonSkip`) and the
    /// enable-group children it could not place. The first reason given
    /// for a reference is kept; one placed elsewhere is not listed.
    pub skipped: Vec<(String, String)>,
    /// Presence copies on this map: the copy's reference and the
    /// original's.
    pub copies: Vec<(String, String)>,
    /// The map's trigger volumes ([`trigger_spots`]).
    pub triggers: Vec<TriggerSpot>,
    /// The mines the world laid, by reference ([`mines`]).
    pub mines: BTreeMap<String, transpile::ir::PlacedMine>,
    /// The trigger volumes whose centre no window holds ([`reaching_box`]):
    /// their references, which `references` does not have.
    pub from_outside: Vec<&'a mir::Reference>,
    /// Critter references the catalogue marks hostile.
    pub hostile: BTreeSet<String>,
    /// The PID of each key item the layer holds ([`key_pids_of`]).
    pub key_pids: BTreeMap<String, u32>,
    /// References whose flag and enable parent the stage changed for the
    /// slicer: what the source says.
    pub originals: BTreeMap<String, Original>,
    // ---- task T9: what the `sim` stage needs beyond the index
    /// Where each reference of the map's cells that is on no object of
    /// the map would stand ([`marker_spots`]); the index lists those that
    /// are markers ([`MarkerRef`], source `cell`).
    pub positions: Vec<MarkerSpot>,
    /// References outside the maps' cells that a package names and that
    /// project onto this map ([`outside_markers`]).
    pub outside: Vec<OutsideSpot>,
    /// The map is an interior.
    pub interior: bool,
    /// Per elevation, the walkable hexes as the builder left them (40,000
    /// entries by hex, passages included: `BuiltMap::walkable`).
    pub walkable: Vec<(u8, Vec<bool>)>,
    /// The map's doors that lead to another map ([`ExitFact`]).
    pub exits: Vec<ExitFact>,
    /// The elevation and hex of each world-map exit grid
    /// (`BuiltMap::world_grids`).
    pub world_grids: Vec<(u8, i32)>,
    /// The doors that lie flat over a stair between two elevations of the
    /// map (contracts 14.77), with the grids of its ends.
    pub stair_doors: Vec<ExitFact>,
    /// An exterior map's hexes by source cell ([`cell_runs`]).
    pub cells: Vec<CellRuns>,
    /// The PID of every item prototype the items catalogue made, by the
    /// item's base form key ([`item_pids_of`]).
    pub items: BTreeMap<String, u32>,
    /// The people scripts make, on the layer's first map alone.
    pub made: Vec<MadeKind>,
    /// The readability dial `world_yaw_deg` the map was built with
    /// (`mir::WorldYaw::degrees`): its hexes are those of the turned
    /// world. 0 for none.
    pub world_yaw_deg: f64,
    /// The district this map is of a split source; `None` for none.
    pub district: Option<DistrictTag>,
    /// The hub pocket this map is, or the hub an interior belongs to.
    pub pocket: Option<PocketTag>,
    pub hub: Option<String>,
    /// What the map shows of the source, in a whole-world layer: whoever
    /// stands in no map's window is listed too ([`missing_people`]).
    /// With the form key of its cell or worldspace.
    pub shows: Option<(String, Shows)>,
}

/// The part of the source a map shows.
#[derive(Debug, Clone, Copy)]
pub struct Shows {
    /// Its window, in the map's (turned) space.
    pub window: mir::MapWindow,
    /// The map's turn.
    pub yaw: mir::WorldYaw,
}

/// Hexes along one side of a map.
const MAP_SIDE_HEXES: f64 = 200.0;

impl Shows {
    /// How many hexes past the window's edge a source point lies: 0 inside.
    pub fn hexes_outside(&self, position: [f64; 2]) -> f64 {
        let [x, y] = self.yaw.apply_xy64(position[0], position[1]);
        let size = f64::from(self.window.size);
        let (west, north) = (
            f64::from(self.window.x_west),
            f64::from(self.window.y_north),
        );
        let past = [west - x, x - west - size, y - north, north - size - y];
        past.into_iter().fold(0.0, f64::max) * MAP_SIDE_HEXES / size
    }
}

/// Lists in `unplaced` every person and creature of the source the index does
/// not name yet, so that nobody is missing without a word: `sources` are the
/// maps that show a part of the source, each with the form key of its cell
/// or worldspace.
pub fn missing_people(
    index: &mut PlacementIndex,
    people: &[mir::PlacedPerson],
    sources: &[(&str, String, Shows)],
) {
    let known: BTreeSet<String> = index
        .placed
        .iter()
        .filter_map(|p| p.reference.clone())
        .chain(index.unplaced.iter().map(|u| u.reference.clone()))
        .collect();
    for person in people {
        let reference = person.form.to_string();
        if known.contains(&reference) {
            continue;
        }
        let place = |key: &Option<mir::FormKey>| key.as_ref().map(ToString::to_string);
        let cell = place(&person.cell);
        let home = place(&person.worldspace).or_else(|| cell.clone());
        let nearest = person.position.and_then(|p| {
            sources
                .iter()
                .filter(|(_, source, _)| Some(source) == home.as_ref())
                .map(|(stem, _, shows)| (shows.hexes_outside(p), *stem))
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)))
        });
        let (reason, detail) = if person.deleted {
            (UnplacedReason::Deleted, None)
        } else if person.base_sig.is_none() {
            let base = place(&person.base).unwrap_or_else(|| "none".to_owned());
            (
                UnplacedReason::Skipped,
                Some(format!("its base {base} is not in the data")),
            )
        } else if let Some((hexes, stem)) = nearest {
            let detail = format!(
                "{:.0} hexes outside {stem}, the nearest window",
                hexes.ceil()
            );
            (UnplacedReason::OutsideWindow, Some(detail))
        } else {
            let what = match &person.worldspace {
                Some(w) => format!("worldspace {w} has no map"),
                None => format!("cell {} has no map", cell.as_deref().unwrap_or("none")),
            };
            (UnplacedReason::NoMap, Some(what))
        };
        index.unplaced.push(UnplacedRef {
            map: String::new(),
            reference,
            kind: PlacedKind::Critter,
            editor_id: person.editor_id.clone(),
            base: place(&person.base),
            base_kind: person.base_sig.clone(),
            base_editor_id: person.base_editor_id.clone(),
            enable_parent: None,
            group: None,
            initially_disabled: person.initially_disabled,
            lock: None,
            linked_ref: None,
            reason,
            detail,
        });
    }
    index.sort();
}

/// A slicer run's skips as [`StageMap::skipped`] takes them.
pub fn slicer_skips(sliced: &map_slicer::Sliced) -> impl Iterator<Item = (String, String)> + '_ {
    sliced
        .skipped
        .iter()
        .map(|s| (s.reference.clone(), format!("slicer: {}", s.reason)))
}

/// The hostile critters of a catalogue report, by reference.
pub fn hostile_of(report: Option<&crate::catalogue::CatalogueReport>) -> BTreeSet<String> {
    report
        .map(|r| {
            r.people
                .iter()
                .filter(|p| p.side.hostile)
                .map(|p| p.reference.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The key items of a build's loot report, by the key's base form key: the
/// PID of the prototype the items catalogue made for each.
pub fn key_pids_of(loot: Option<&map_builder::LootReport>) -> BTreeMap<String, u32> {
    loot.map(|l| {
        l.items
            .iter()
            .filter(|i| i.kind == "key")
            .map(|i| (i.key.clone(), i.pid))
            .collect()
    })
    .unwrap_or_default()
}

/// Every item prototype a build's loot report made, by the item's base
/// form key (keys included): the PIDs the `sim` stage gives `AddItem` and
/// the other words that name an item that is not placed.
pub fn item_pids_of(loot: Option<&map_builder::LootReport>) -> BTreeMap<String, u32> {
    loot.map(|l| l.items.iter().map(|i| (i.key.clone(), i.pid)).collect())
        .unwrap_or_default()
}

/// Where every reference of `references` that became no object of the map
/// would stand: not deleted, with a finite position on the map, not a
/// trigger volume (the index lists those as triggers), and not in `placed`
/// (the references the builder made objects of). The hex is the map
/// stage's own projection (`Frame::hex_of_source`), the elevation the one
/// `elevation_of` names. Sorted by reference.
pub fn marker_spots(
    references: &[mir::Reference],
    placed: &BTreeSet<&str>,
    frame: &map_builder::walk::Frame,
    elevation_of: impl Fn(&mir::Reference) -> u8,
) -> Vec<MarkerSpot> {
    let mut out: Vec<MarkerSpot> = references
        .iter()
        .filter(|r| !r.flags.deleted && !r.trigger_volume && r.transform.is_finite())
        .filter(|r| !placed.contains(r.form.to_string().as_str()))
        .filter_map(|r| {
            let [x, y, _] = r.transform.position;
            Some(MarkerSpot {
                reference: r.form.to_string(),
                elevation: elevation_of(r),
                hex: frame.hex_of_source(f64::from(x), f64::from(y))?,
            })
        })
        .collect();
    out.sort_by(|a, b| a.reference.cmp(&b.reference));
    out.dedup_by(|a, b| a.reference == b.reference);
    out
}

/// Moves the spots on the map's rim further in, each on its own elevation
/// ([`map_builder::walk::inward`]): whoever walked there would never get
/// away. A marker of the map (`own`) stays on the part of the ground it
/// stands on, an island too; any other, and one from outside the window,
/// goes to `reached`, the ground people come to from where the player
/// enters.
pub fn off_the_rim<'a>(
    spots: impl Iterator<Item = &'a mut MarkerSpot>,
    own: bool,
    walkable: &[Vec<bool>],
    reached: &[Vec<bool>],
) {
    use map_builder::walk::{inward, own_ground};
    for spot in spots.filter(|s| map_builder::islands::on_border(s.hex)) {
        let e = usize::from(spot.elevation);
        let (Some(mask), Some(reached)) = (walkable.get(e), reached.get(e)) else {
            continue;
        };
        let part = own.then(|| own_ground(mask, spot.hex)).flatten();
        spot.hex = inward(spot.hex, part.as_deref().unwrap_or(reached));
    }
}

/// The references a package names (its location or target,
/// `mir::Records::ref_referrals`) that are not among `known` (the
/// references of the layer's maps) and that stand in the worldspace
/// `worldspace` at a position the frame puts on the map: each with its
/// hex on the elevation `elevation_at` gives its (turned) position. Empty when the MIR cannot say (an extract older
/// than records revision 1). Sorted by reference.
///
/// The records hold source positions: each is turned by `yaw`, the map's
/// readability turn (`world_yaw_deg`), before it is projected.
pub fn outside_markers(
    records: &mir::Records,
    worldspace: &mir::FormKey,
    frame: &map_builder::walk::Frame,
    known: &BTreeSet<String>,
    yaw: &mir::WorldYaw,
    elevation_at: impl Fn([f32; 3]) -> u8,
) -> Vec<OutsideSpot> {
    let Ok(referrals) = records.ref_referrals() else {
        return Vec::new();
    };
    let named: BTreeSet<mir::FormKey> = referrals
        .into_iter()
        .filter(|r| {
            matches!(
                r.reason,
                mir::RefReason::PackageLocation | mir::RefReason::PackageTarget
            )
        })
        .map(|r| r.reference)
        .filter(|r| !known.contains(&r.to_string()))
        .collect();
    let mut out = Vec::new();
    for reference in named {
        let Ok(Some(row)) = records.placed_ref(&reference) else {
            continue;
        };
        if row.worldspace.as_ref() != Some(worldspace) {
            continue;
        }
        let Some([x, y, z]) = row.position else {
            continue;
        };
        if !(x.is_finite() && y.is_finite()) {
            continue;
        }
        let [x, y] = yaw.apply_xy64(x, y);
        let Some(hex) = frame.hex_of_source(x, y) else {
            continue;
        };
        out.push(OutsideSpot {
            spot: MarkerSpot {
                reference: reference.to_string(),
                elevation: elevation_at([x as f32, y as f32, z as f32]),
                hex,
            },
            base: row.base.map(|b| b.to_string()),
            base_kind: row.base_sig,
        });
    }
    out
}

// ---- The map stage's facts for `sim`: `map-sim.json` ----------------------

/// The facts file's name, beside the placement index (not in the layer).
pub const FACTS_FILE: &str = "map-sim.json";

/// The facts file's schema version.
pub const FACTS_SCHEMA_VERSION: u32 = 1;

/// A door of a map that leads to another map: what a presence copy that
/// leaves while watched walks to (spec 7.6, `SimSlice::exits`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExitFact {
    /// The door reference's form key.
    pub door: String,
    /// The door's elevation and hex on this map.
    pub elevation: u8,
    pub hex: i32,
    /// The destination map's stem.
    pub to: String,
    /// The door's exit grid hexes on this map (on its elevation), as
    /// written: where a door's default action for the player puts the
    /// player. Optional (serde default), schema 1 unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<i32>,
}

/// The walkable hexes of one elevation, as inclusive runs: `"a-b c d-e"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkRuns {
    pub elevation: u8,
    /// How many hexes the runs hold.
    pub count: u32,
    /// The runs, ascending, separated by one space; a run of one hex is
    /// the hex alone.
    pub runs: String,
}

impl WalkRuns {
    /// The runs of a 40,000-entry walkable mask.
    pub fn of_mask(elevation: u8, mask: &[bool]) -> Self {
        let mut parts: Vec<String> = Vec::new();
        let mut count = 0u32;
        let mut hex = 0usize;
        while hex < mask.len() {
            if !mask[hex] {
                hex += 1;
                continue;
            }
            let start = hex;
            while hex < mask.len() && mask[hex] {
                hex += 1;
            }
            let end = hex - 1;
            count += (end - start + 1) as u32;
            parts.push(if end == start {
                start.to_string()
            } else {
                format!("{start}-{end}")
            });
        }
        Self {
            elevation,
            count,
            runs: parts.join(" "),
        }
    }

    /// The hexes, ascending.
    pub fn hexes(&self) -> Result<Vec<u32>, PlacementError> {
        let bad = |part: &str| fail(FACTS_FILE, format!("walkable run {part:?} does not parse"));
        let mut out = Vec::with_capacity(self.count as usize);
        for part in self.runs.split_ascii_whitespace() {
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => (a, b),
                None => (part, part),
            };
            let (a, b): (u32, u32) = (
                a.parse().map_err(|_| bad(part))?,
                b.parse().map_err(|_| bad(part))?,
            );
            if b < a || b >= 40_000 {
                return Err(bad(part));
            }
            out.extend(a..=b);
        }
        Ok(out)
    }
}

/// The ranges of a runs text as [`WalkRuns::runs`] writes it (`"a-b c"`):
/// first and last hex of each run, inclusive, in the text's order; a part
/// that does not parse, or runs backwards or off the grid, is left out.
pub fn parse_runs(runs: &str) -> Vec<[i32; 2]> {
    runs.split_ascii_whitespace()
        .filter_map(|part| {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let (a, b): (i32, i32) = (a.parse().ok()?, b.parse().ok()?);
            (0 <= a && a <= b && b < 40_000).then_some([a, b])
        })
        .collect()
}

/// The hexes of an exterior map that one source cell covers (the cell
/// holding the source point under each hex's centre): what `GetInCell`
/// asks of a hex on a map made from many cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellRuns {
    /// The cell's form key, its editor id (when it has one) and its grid.
    pub cell: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_id: Option<String>,
    pub x: i32,
    pub y: i32,
    /// The hexes, as [`WalkRuns::runs`] writes them (every elevation alike).
    pub count: u32,
    pub runs: String,
}

/// The [`CellRuns`] of an exterior map: every hex of its frame whose
/// centre's source point lies in one of `cells` (exterior cells), in hex
/// order of each cell's first hex. A hex over a cell not among them is in
/// none.
pub fn cell_runs(frame: &map_builder::walk::Frame, cells: &[mir::CellDoc]) -> Vec<CellRuns> {
    let mut by_grid: BTreeMap<(i32, i32), (&mir::CellDoc, Vec<bool>)> = BTreeMap::new();
    for cell in cells {
        if let mir::CellLocation::Exterior { x, y, .. } = &cell.location {
            by_grid
                .entry((*x, *y))
                .or_insert_with(|| (cell, vec![false; 40_000]));
        }
    }
    for hex in 0..40_000i32 {
        let Some(tile) = frame.hex_centre_tile(hex) else {
            continue;
        };
        let [x, y] = frame.source_of_tile(tile);
        let grid = mir::cell_of(&[x as f32, y as f32, 0.0]);
        if let Some((_, mask)) = by_grid.get_mut(&grid) {
            mask[hex as usize] = true;
        }
    }
    let mut out: Vec<CellRuns> = by_grid
        .into_iter()
        .filter_map(|((x, y), (cell, mask))| {
            let runs = WalkRuns::of_mask(0, &mask);
            (runs.count > 0).then(|| CellRuns {
                cell: cell.form.to_string(),
                editor_id: cell.editor_id.clone(),
                x,
                y,
                count: runs.count,
                runs: runs.runs,
            })
        })
        .collect();
    out.sort_by(|a, b| a.cell.cmp(&b.cell));
    out
}

/// One map's facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapFacts {
    /// The map's stem.
    pub stem: String,
    /// An interior (`IsInInterior`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub interior: bool,
    /// The walkable hexes, per elevation.
    pub walkable: Vec<WalkRuns>,
    /// Doors to other maps, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<ExitFact>,
    /// The elevation and hex of each world-map exit grid (contracts
    /// 14.115). Optional (serde default), schema 1 unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub world_grids: Vec<(u8, i32)>,
    /// Doors flat over a stair, one entry for the grids of each of its ends
    /// (contracts 14.77); left out when there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stair_doors: Vec<ExitFact>,
    /// An exterior map's hexes by source cell ([`cell_runs`]); empty for an
    /// interior, and on maps built before it was written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<CellRuns>,
}

/// `map-sim.json`: what the map stage knows that the `sim` stage needs and
/// the placement index does not carry (walkable masks, exits, item PIDs,
/// which maps are interiors). Written by [`write_for_stage`] with the
/// index; deterministic like it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageFacts {
    /// [`FACTS_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The layer's maps that the stage built, by stem.
    pub maps: Vec<MapFacts>,
    /// Item base form key to its prototype's PID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, u32>,
    /// The people scripts make: prototypes nobody was placed with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<MadeKind>,
}

/// Somebody a script makes at run time (contracts 14.163).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeKind {
    /// The base form key.
    pub base: String,
    pub pid: u32,
    /// The references it is made at.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<String>,
    /// The goods it comes with, which no prototype holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kit: Vec<KitItem>,
}

/// One kind of goods of a [`MadeKind`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitItem {
    pub pid: u32,
    pub count: u32,
    /// In the hand or worn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub put_on: bool,
}

impl MadeKind {
    pub fn new(
        base: &mir::FormKey,
        at: &BTreeSet<mir::FormKey>,
        mould: &map_builder::MouldReport,
    ) -> Self {
        let kit = mould.kit.iter().map(|&(pid, count, place)| KitItem {
            pid,
            count,
            put_on: place != map_builder::KitPlace::Carried,
        });
        Self {
            base: base.to_string(),
            pid: mould.pid,
            at: at.iter().map(ToString::to_string).collect(),
            kit: kit.collect(),
        }
    }
}

impl StageFacts {
    /// The file's text: pretty JSON and a final newline.
    pub fn to_text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Parses the file's text and checks its schema version.
    pub fn from_text(text: &str) -> Result<Self, PlacementError> {
        let facts: StageFacts = serde_json::from_str(text).map_err(|e| fail(FACTS_FILE, e))?;
        if facts.schema_version != FACTS_SCHEMA_VERSION {
            return Err(fail(
                FACTS_FILE,
                format!(
                    "schema version {} where this build reads {FACTS_SCHEMA_VERSION}; run the \
                     map stage again",
                    facts.schema_version
                ),
            ));
        }
        Ok(facts)
    }
}

/// Reads `<out>/map-sim.json`; `None` when there is none.
pub fn read_facts(out: &Path) -> Result<Option<StageFacts>, PlacementError> {
    let path = out.join(FACTS_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| fail(FACTS_FILE, e))?;
    StageFacts::from_text(&text).map(Some)
}

/// Pure marker references skipped by the slicer's `"marker"` model pattern
/// never represent visible scenery and are safe to emit as [`MarkerRef`]s even
/// when they belong to an enable group (the transpiler skips `marker == true`
/// / `pid == None` entries in state tables).
fn is_marker_skip(detail: Option<&str>) -> bool {
    detail.is_some_and(|d| d.contains("skip pattern \"marker\""))
}

/// Adds the markers of `maps` to an index [`build`] made: every unplaced
/// entry of a map that is scenery, not deleted, in no enable group (unless it
/// is a marker: skipped as one, or of a base skipped as one), and has a position ([`StageMap::positions`]),
/// then each outside reference the index does not name yet. Non-marker group
/// members are left out (the state tables would take a marker for an object)
/// and counted in a note.
fn add_markers(index: &mut PlacementIndex, maps: &[StageMap<'_>]) {
    // A base the slicer's pattern skipped as a marker is a marker also where
    // the reference was skipped for being disabled (contracts 14.222).
    let marker_bases: BTreeSet<String> = index
        .unplaced
        .iter()
        .filter(|u| is_marker_skip(u.detail.as_deref()))
        .filter_map(|u| u.base.clone())
        .collect();
    let mut known: BTreeSet<String> = index
        .placed
        .iter()
        .filter_map(|p| p.reference.clone())
        .chain(index.unplaced.iter().map(|u| u.reference.clone()))
        .chain(index.triggers.iter().map(|t| t.reference.clone()))
        .collect();
    for map in maps {
        let Some(number) = index.map(map.stem).map(|m| m.number) else {
            continue;
        };
        let positions: BTreeMap<&str, &MarkerSpot> = map
            .positions
            .iter()
            .map(|p| (p.reference.as_str(), p))
            .collect();
        let mut grouped = 0usize;
        let mut added = Vec::new();
        for entry in index.unplaced.iter().filter(|u| u.map == map.stem) {
            if entry.kind != PlacedKind::Scenery || entry.reason == UnplacedReason::Deleted {
                continue;
            }
            let Some(spot) = positions.get(entry.reference.as_str()) else {
                continue;
            };
            let marker = is_marker_skip(entry.detail.as_deref())
                || entry
                    .base
                    .as_ref()
                    .is_some_and(|b| marker_bases.contains(b));
            if entry.group.is_some() && !marker {
                grouped += 1;
                continue;
            }
            added.push(MarkerRef {
                map: map.stem.to_owned(),
                map_number: number,
                elevation: spot.elevation,
                hex: spot.hex,
                reference: entry.reference.clone(),
                editor_id: entry.editor_id.clone(),
                base: entry.base.clone(),
                base_editor_id: entry.base_editor_id.clone(),
                source: MarkerSource::Cell,
            });
        }
        let cell = added.len();
        for outside in &map.outside {
            if !known.insert(outside.spot.reference.clone()) {
                continue;
            }
            added.push(MarkerRef {
                map: map.stem.to_owned(),
                map_number: number,
                elevation: outside.spot.elevation,
                hex: outside.spot.hex,
                reference: outside.spot.reference.clone(),
                editor_id: None,
                base: outside.base.clone(),
                base_editor_id: None,
                source: MarkerSource::Outside,
            });
        }
        if !added.is_empty() || grouped > 0 {
            index.notes.push(format!(
                "{}: {} markers ({cell} of its cells, {} outside them named by a package); \
                 {grouped} unplaced group members left out of the markers",
                map.stem,
                added.len(),
                added.len() - cell
            ));
        }
        index.markers.extend(added);
    }
    index.sort();
}

/// The facts of `maps` (`map-sim.json`).
fn stage_facts(maps: &[StageMap<'_>]) -> StageFacts {
    let mut facts = StageFacts {
        schema_version: FACTS_SCHEMA_VERSION,
        ..StageFacts::default()
    };
    for map in maps {
        let mut exits = map.exits.clone();
        exits.sort();
        exits.dedup();
        let mut stair_doors = map.stair_doors.clone();
        stair_doors.sort();
        let mut walkable: Vec<WalkRuns> = map
            .walkable
            .iter()
            .map(|(elevation, mask)| WalkRuns::of_mask(*elevation, mask))
            .collect();
        walkable.sort_by_key(|w| w.elevation);
        facts.maps.push(MapFacts {
            stem: map.stem.to_owned(),
            interior: map.interior,
            walkable,
            exits,
            world_grids: map.world_grids.clone(),
            stair_doors,
            cells: map.cells.clone(),
        });
        facts
            .items
            .extend(map.items.iter().map(|(k, v)| (k.clone(), *v)));
        facts.made.extend(map.made.iter().cloned());
    }
    facts.maps.sort_by(|a, b| a.stem.cmp(&b.stem));
    facts
}

/// A trigger volume's primitive: the shape and the extent along the
/// reference's local X, Y and Z, as stored (`fnv_esm::Primitive`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriggerBounds {
    /// `box` or `sphere`.
    pub shape: &'static str,
    /// The extents; a box reaches from `-half` to `+half` along each axis
    /// (public documentation reads the stored bounds as half-extents; the
    /// reading is not verified), a sphere's first is its radius.
    pub half: [f32; 3],
}

/// The primitive of a trigger reference (`mir::Reference::primitive`): a
/// box or a sphere. `None` when the reference has no primitive or its shape
/// is neither (a portal box or a code no layout is known for is not a
/// trigger), so the trigger is listed with its hex and no radius.
pub fn trigger_bounds(reference: &mir::Reference) -> Option<TriggerBounds> {
    let primitive = reference.primitive?;
    let shape = match primitive.shape {
        mir::PrimitiveShape::Box => "box",
        mir::PrimitiveShape::Sphere => "sphere",
        mir::PrimitiveShape::PortalBox | mir::PrimitiveShape::Other(_) => return None,
    };
    Some(TriggerBounds {
        shape,
        half: primitive.bounds,
    })
}

/// The hex radius around the hex under a volume's centre that covers its
/// footprint: the largest hex distance from the centre's hex to a corner
/// of the box (rotated by `yaw`, scaled), or to the four points a sphere's
/// radius reaches. A corner that falls off the map is pulled in along its
/// line to the centre until it is on the map (bisection to the map's edge),
/// since nothing can stand beyond it. `None` when the centre is off the map.
pub fn project_trigger(
    frame: &map_builder::walk::Frame,
    centre: [f32; 2],
    yaw: f32,
    scale: f32,
    bounds: TriggerBounds,
) -> Option<u32> {
    let from = frame.hex_of_source(f64::from(centre[0]), f64::from(centre[1]))?;
    let (sin, cos) = (f64::from(yaw).sin(), f64::from(yaw).cos());
    let [hx, hy, _] = bounds.half.map(|h| f64::from(h) * f64::from(scale));
    let corners: Vec<[f64; 2]> = if bounds.shape == "sphere" {
        vec![[hx, 0.0], [-hx, 0.0], [0.0, hx], [0.0, -hx]]
    } else {
        vec![[hx, hy], [hx, -hy], [-hx, hy], [-hx, -hy]]
    };
    let mut radius = 0;
    for [dx, dy] in corners {
        let at = |t: f64| {
            let (dx, dy) = (dx * t, dy * t);
            // Positive yaw turns clockwise seen from above (contracts
            // section 1).
            let x = f64::from(centre[0]) + dx * cos + dy * sin;
            let y = f64::from(centre[1]) - dx * sin + dy * cos;
            frame.hex_of_source(x, y)
        };
        let to = match at(1.0) {
            Some(hex) => hex,
            None => {
                // Off the map: the farthest point of the line that is on it.
                let (mut on, mut off) = (0.0_f64, 1.0_f64);
                for _ in 0..32 {
                    let middle = (on + off) / 2.0;
                    if at(middle).is_some() {
                        on = middle;
                    } else {
                        off = middle;
                    }
                }
                at(on)?
            }
        };
        radius = radius.max(vault_formats::HexGrid::lattice_distance(from, to).ok()?);
    }
    u32::try_from(radius).ok()
}

/// A box's two pairs of sides as inequalities over a hex's lattice
/// coordinates ([`transpile::ir::TriggerBox`]), read from the frame's own
/// hex centres. Each pair is widened by half the largest step between
/// neighbouring hexes across it, which is the least that lets no walker
/// step over the box, however thin it is. `None` for a sphere, a box
/// without a finite size or a centre off the map.
pub fn project_box(
    frame: &map_builder::walk::Frame,
    centre: [f32; 2],
    yaw: f32,
    scale: f32,
    bounds: TriggerBounds,
) -> Option<transpile::ir::TriggerBox> {
    let from = frame.hex_of_source(f64::from(centre[0]), f64::from(centre[1]))?;
    box_sides(frame, centre, yaw, scale, bounds, Some(from))
}

/// [`project_box`]'s sides, for a centre off the map too (`from`, the hex
/// under it, is `None`).
fn box_sides(
    frame: &map_builder::walk::Frame,
    centre: [f32; 2],
    yaw: f32,
    scale: f32,
    bounds: TriggerBounds,
    from: Option<i32>,
) -> Option<transpile::ir::TriggerBox> {
    use transpile::ir::TriggerBox;
    if bounds.shape != "box" {
        return None;
    }
    let source = |hex: i32| Some(frame.source_of_tile(frame.hex_centre_tile(hex)?));
    // The lattice is affine: one origin and two steps give every centre.
    const ORIGIN: i32 = 100 * 200 + 100;
    let origin = source(ORIGIN)?;
    let step = |hex: i32, over: f64| {
        let at = source(hex)?;
        Some([(at[0] - origin[0]) / over, (at[1] - origin[1]) / over])
    };
    let column = step(ORIGIN + 2, 2.0)?;
    let half_row = step(ORIGIN + 200, 2.0)?;
    let [u0, v0] = TriggerBox::lattice(ORIGIN).map(f64::from);
    let (sin, cos) = (f64::from(yaw).sin(), f64::from(yaw).cos());
    let axes = [([cos, -sin], bounds.half[0]), ([sin, cos], bounds.half[1])];
    let mut sides = [[0_i32; 4]; 2];
    for (side, (axis, half)) in sides.iter_mut().zip(axes) {
        let along = |v: [f64; 2]| v[0] * axis[0] + v[1] * axis[1];
        let (a, b) = (along(column), along(half_row));
        let c = along([
            origin[0] - f64::from(centre[0]),
            origin[1] - f64::from(centre[1]),
        ]) - a * u0
            - b * v0;
        // The three directions of a hex's neighbours: a row, and a column
        // up or down by half a row.
        let widest = [2.0 * b, a + b, a - b]
            .into_iter()
            .fold(0.0_f64, |w, s| w.max(s.abs()));
        // The hex under the centre is always covered.
        let under = from.map_or(0.0, |hex| {
            let [u, v] = TriggerBox::lattice(hex).map(f64::from);
            (a * u + b * v + c).abs()
        });
        let limit = (f64::from(half * scale).abs() + widest / 2.0).max(under);
        if !(widest > 0.0 && limit.is_finite() && c.is_finite()) {
            return None;
        }
        // Whole numbers, fine enough that the map's far corner is off by
        // well under a hundredth of a hex.
        let unit = f64::from(1 << 16) / widest;
        // What rounding the other three can cost, a hundredth of a hex.
        let slack = 650.0 / unit;
        for (slot, value) in side.iter_mut().zip([a, b, c, limit + slack]) {
            let value = (value * unit).round();
            if value.abs() > f64::from(1 << 29) {
                return None;
            }
            *slot = value as i32;
        }
    }
    Some(TriggerBox { sides })
}

/// How far outside a box a person can stand and still be on a hex it covers,
/// in source units: a hex's width and the half step the box is widened by,
/// on the widest hexes a map is written with, rounded up.
const BESIDE_BOX: f64 = 1_000.0;

/// The people among `references` who stand outside the box `volume` in the
/// source, but near it, sorted. Heights do not count, as for the hexes.
/// Empty for a sphere.
fn beside_box<'a>(
    references: impl IntoIterator<Item = &'a mir::Reference>,
    volume: &mir::Reference,
    bounds: TriggerBounds,
) -> Vec<String> {
    if bounds.shape != "box" {
        return Vec::new();
    }
    let [cx, cy, _] = volume.transform.position.map(f64::from);
    let yaw = f64::from(volume.transform.rotation[2]);
    let (sin, cos) = (yaw.sin(), yaw.cos());
    let half = bounds
        .half
        .map(|h| (f64::from(h) * f64::from(volume.transform.scale)).abs());
    let mut out: Vec<String> = references
        .into_iter()
        .filter(|r| {
            matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA")) && r.transform.is_finite()
        })
        .filter(|r| {
            let [x, y, _] = r.transform.position.map(f64::from);
            let (dx, dy) = (x - cx, y - cy);
            // Along the box's own axes ([`project_box`]).
            let along = [(dx * cos - dy * sin).abs(), (dx * sin + dy * cos).abs()];
            let inside = along[0] <= half[0] && along[1] <= half[1];
            !inside && along[0] <= half[0] + BESIDE_BOX && along[1] <= half[1] + BESIDE_BOX
        })
        .map(|r| r.form.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Those of a box's [`TriggerSpot::outside`] who are placed on a hex it
/// covers: on the grid they stand in it, in the source beside it.
fn counted_in(trigger: &TriggerSpot, placed: &[PlacedRef], stem: &str) -> Vec<String> {
    let (Some(sides), Some(radius)) = (&trigger.sides, trigger.radius) else {
        return Vec::new();
    };
    placed
        .iter()
        .filter(|p| {
            p.map == stem
                && (p.elevation == trigger.elevation
                    || trigger.storeys.iter().any(|(e, _)| *e == p.elevation))
                && p.reference
                    .as_ref()
                    .is_some_and(|r| trigger.outside.binary_search(r).is_ok())
                && sides.covers(p.hex)
                && vault_formats::HexGrid::lattice_distance(trigger.hex, p.hex)
                    .is_ok_and(|d| d <= radius as i32)
        })
        .filter_map(|p| p.reference.clone())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

/// The part of a trigger box on the map when its centre lies off it
/// (contracts 14.108): the covered hex in the middle of it, the radius from
/// there that holds the rest, and the box's own sides; with it how many
/// hexes it covers. `people` are the references the box may stand beside.
/// `None` when it reaches no hex, or is no box, or its centre is on the map.
pub fn reaching_box<'a>(
    frame: &map_builder::walk::Frame,
    volume: &mir::Reference,
    people: impl Iterator<Item = &'a mir::Reference>,
) -> Option<(TriggerSpot, usize)> {
    use transpile::ir::TriggerBox;
    let [x, y, _] = volume.transform.position;
    if frame.hex_of_source(f64::from(x), f64::from(y)).is_some() {
        return None;
    }
    let bounds = trigger_bounds(volume)?;
    let (yaw, scale) = (volume.transform.rotation[2], volume.transform.scale);
    let sides = box_sides(frame, [x, y], yaw, scale, bounds, None)?;
    let covered: Vec<i32> = (0..40_000).filter(|hex| sides.covers(*hex)).collect();
    let n = i32::try_from(covered.len()).ok().filter(|n| *n > 0)?;
    let sum = covered.iter().fold([0_i32; 2], |[u, v], hex| {
        let [a, b] = TriggerBox::lattice(*hex);
        [u + a, v + b]
    });
    let hex = *covered.iter().min_by_key(|hex| {
        let [a, b] = TriggerBox::lattice(**hex);
        ((a - sum[0] / n).abs() + (b - sum[1] / n).abs(), **hex)
    })?;
    let radius = covered
        .iter()
        .filter_map(|to| vault_formats::HexGrid::lattice_distance(hex, *to).ok())
        .max()?;
    let spot = TriggerSpot {
        reference: volume.form.to_string(),
        elevation: 0,
        hex,
        shape: Some(bounds.shape.to_owned()),
        radius: u32::try_from(radius).ok(),
        sides: Some(sides),
        outside: beside_box(people, volume, bounds),
        passed: Vec::new(),
        storeys: Vec::new(),
    };
    Some((spot, covered.len()))
}

/// The trigger volumes among `references` as the index lists them: the
/// hex under each one's centre, on the elevation `elevation_of` names,
/// with the radius and shape when [`trigger_bounds`] knows them. A deleted
/// reference or one off the map is left out.
pub fn trigger_spots(
    references: &[mir::Reference],
    frame: &map_builder::walk::Frame,
    elevation_of: impl Fn(&mir::Reference) -> (u8, Vec<(u8, u32)>),
) -> Vec<TriggerSpot> {
    let mut out: Vec<TriggerSpot> = references
        .iter()
        .filter(|r| r.trigger_volume && !r.flags.deleted && r.transform.is_finite())
        .filter_map(|r| {
            let [x, y, _] = r.transform.position;
            let hex = frame.hex_of_source(f64::from(x), f64::from(y))?;
            let bounds = trigger_bounds(r);
            let (elevation, storeys) = elevation_of(r);
            Some(TriggerSpot {
                reference: r.form.to_string(),
                elevation,
                hex,
                shape: bounds.map(|b| b.shape.to_owned()),
                radius: bounds.and_then(|b| {
                    project_trigger(frame, [x, y], r.transform.rotation[2], r.transform.scale, b)
                }),
                sides: bounds.and_then(|b| {
                    project_box(frame, [x, y], r.transform.rotation[2], r.transform.scale, b)
                }),
                outside: bounds.map_or_else(Vec::new, |b| beside_box(references, r, b)),
                passed: Vec::new(),
                storeys,
            })
        })
        .collect();
    out.sort_by(|a, b| a.reference.cmp(&b.reference));
    out.dedup_by(|a, b| a.reference == b.reference);
    out
}

/// The mines the world laid among `references` (`mir::Reference::armed`), by
/// reference: distances as the hexes a circle of that radius reaches on this
/// map, the damage of the weapon the catalogue made of the mine.
pub fn mines(
    references: &[mir::Reference],
    frame: &map_builder::walk::Frame,
    catalogue: Option<&map_builder::Catalogue>,
) -> BTreeMap<String, transpile::ir::PlacedMine> {
    let ticks = |seconds: f32| (f64::from(seconds) * 10.0).round().clamp(0.0, 600.0) as u32;
    let mut out = BTreeMap::new();
    for r in references {
        let Some(armed) = r
            .armed
            .filter(|_| !r.flags.deleted && r.transform.is_finite())
        else {
            continue;
        };
        let weapon = catalogue.and_then(|c| c.items.get(&r.base.to_string()));
        let Some(map_builder::ItemKind::Weapon(weapon)) = weapon.map(|w| &w.kind) else {
            continue;
        };
        let [x, y, _] = r.transform.position;
        let hexes = |radius: f32| {
            let circle = TriggerBounds {
                shape: "sphere",
                half: [radius; 3],
            };
            project_trigger(frame, [x, y], 0.0, 1.0, circle)
        };
        let (Some(reach), Some(blast)) = (hexes(armed.proximity), hexes(armed.radius)) else {
            continue;
        };
        out.insert(
            r.form.to_string(),
            transpile::ir::PlacedMine {
                reach,
                delay: [ticks(armed.shortest.min(armed.timer)), ticks(armed.timer)],
                blast,
                damage: weapon.damage,
                kind: weapon.damage_type as i32,
                experience: armed.experience,
                owner: r
                    .owner
                    .as_ref()
                    .map(|o| transpile::ir::FormKey(o.to_string())),
            },
        );
    }
    out
}

impl<'a> StageMap<'a> {
    /// One map of a layer, from its built map.
    pub fn of_layer(
        stem: &'a str,
        references: &'a [mir::Reference],
        built: &'a map_builder::BuiltMap,
        skipped: Vec<(String, String)>,
    ) -> Self {
        StageMap {
            stem,
            references,
            objects: &built.objects,
            skipped_critters: &built.report.skipped_critters,
            skipped,
            copies: Vec::new(),
            triggers: Vec::new(),
            mines: BTreeMap::new(),
            from_outside: Vec::new(),
            hostile: BTreeSet::new(),
            key_pids: BTreeMap::new(),
            originals: BTreeMap::new(),
            positions: Vec::new(),
            outside: Vec::new(),
            interior: false,
            walkable: Vec::new(),
            exits: Vec::new(),
            world_grids: Vec::new(),
            stair_doors: Vec::new(),
            cells: Vec::new(),
            items: BTreeMap::new(),
            made: Vec::new(),
            world_yaw_deg: 0.0,
            district: None,
            pocket: None,
            hub: None,
            shows: None,
        }
    }
}

fn source_of(reference: &mir::Reference, originals: &BTreeMap<String, Original>) -> SourceRef {
    let key = reference.form.to_string();
    let (initially_disabled, parent) = match originals.get(&key) {
        Some(o) => (o.initially_disabled, o.enable_parent.as_ref()),
        None => (
            reference.flags.initially_disabled,
            reference.enable_parent.as_ref(),
        ),
    };
    SourceRef {
        reference: key,
        editor_id: reference.editor_id.clone(),
        base: Some(reference.base.to_string()),
        base_kind: reference.base_kind.clone(),
        base_editor_id: reference.base_editor_id.clone(),
        critter: !matches!(reference.kind, mir::RefKind::Object),
        enable_parent: parent.map(|p| EnableParent {
            reference: p.reference.to_string(),
            opposite: p.opposite,
        }),
        initially_disabled,
        deleted: reference.flags.deleted,
        lock: reference
            .lock
            .as_ref()
            .map(|l| (l.level, l.key.as_ref().map(ToString::to_string))),
        linked_ref: reference.linked_ref.as_ref().map(ToString::to_string),
        mine: None,
    }
}

/// One map's inputs, owned until [`build`] borrows them.
struct Owned {
    stem: String,
    number: u32,
    references: Vec<SourceRef>,
    objects: Vec<ObjectSpot>,
    skipped: Vec<(String, String)>,
    written: Vec<WrittenObject>,
    copies: Vec<(String, String)>,
    triggers: Vec<TriggerSpot>,
    hostile: BTreeSet<String>,
    key_pids: BTreeMap<String, u32>,
}

/// The map stage's one call, after it has written the layer to
/// `layer_dir`: joins its references and the builder's exact object map
/// with the objects of the written maps and writes
/// `<out>/map-placements.json`.
///
/// `referenced` is `mir::Records::referenced_refs()` (references that a
/// script, quest or package points at); an empty set is fine. `rounds` are
/// the people who go from town to town (contracts 14.182).
pub fn write_for_stage(
    out: &Path,
    layer_dir: &Path,
    game: mir::GameVariant,
    maps: &[StageMap<'_>],
    referenced: &BTreeSet<mir::FormKey>,
    records: Option<&mir::Records>,
    rounds: &BTreeSet<String>,
) -> Result<PathBuf, PlacementError> {
    let (layer_name, written) = {
        let _t = crate::timings::span("read the written maps");
        read_written_maps(layer_dir)?
    };
    let _t = crate::timings::span("join");
    let referenced: BTreeSet<String> = referenced.iter().map(ToString::to_string).collect();
    let mut owned: Vec<Owned> = Vec::new();
    for map in maps {
        let found = written
            .iter()
            .find(|w| w.stem == map.stem)
            .ok_or_else(|| fail(map.stem, "the map is not in the written layer"))?;
        let mut skipped: Vec<(String, String)> = map
            .skipped_critters
            .iter()
            .map(|s| (s.reference.clone(), s.reason.clone()))
            .collect();
        skipped.extend(map.skipped.iter().cloned());
        owned.push(Owned {
            stem: map.stem.to_owned(),
            number: found.number,
            references: map
                .references
                .iter()
                .chain(map.from_outside.iter().copied())
                .map(|r| {
                    let mut source = source_of(r, &map.originals);
                    source.mine = map.mines.get(&source.reference).cloned();
                    source
                })
                .collect(),
            objects: map
                .objects
                .iter()
                .map(|o| ObjectSpot {
                    reference: o.reference.clone(),
                    elevation: o.elevation,
                    id: o.id,
                    hex: o.hex,
                    pid: o.pid,
                    closes: o.closes,
                })
                .collect(),
            skipped,
            written: found.objects.clone(),
            copies: map.copies.clone(),
            triggers: map.triggers.clone(),
            hostile: map.hostile.clone(),
            key_pids: map.key_pids.clone(),
        });
    }
    let inputs: Vec<MapInput<'_>> = owned
        .iter()
        .map(|o| MapInput {
            stem: &o.stem,
            number: o.number,
            references: &o.references,
            objects: &o.objects,
            skipped: &o.skipped,
            written: &o.written,
            copies: &o.copies,
            triggers: &o.triggers,
            hostile: &o.hostile,
            key_pids: &o.key_pids,
        })
        .collect();
    type AncestorGroup = (String, Option<(String, bool)>, bool);
    let mut ancestor_owned: Vec<AncestorGroup> = Vec::new();
    if let Some(records) = records {
        let mut seen: BTreeSet<String> = owned
            .iter()
            .flat_map(|o| o.references.iter().map(|r| r.reference.clone()))
            .collect();
        let mut queue: Vec<String> = owned
            .iter()
            .flat_map(|o| {
                o.references
                    .iter()
                    .filter_map(|r| r.enable_parent.as_ref().map(|p| p.reference.clone()))
            })
            .filter(|k| !seen.contains(k))
            .collect();
        while let Some(key) = queue.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(fk) = key.parse::<mir::FormKey>() else {
                continue;
            };
            let Ok(Some(state)) = records.placed_enable_state(&fk) else {
                continue;
            };
            let parent_str = state.enable_parent.map(|(p, opp)| {
                let ps = p.to_string();
                if !seen.contains(&ps) {
                    queue.push(ps.clone());
                }
                (ps, opp)
            });
            ancestor_owned.push((key, parent_str, state.initially_disabled));
        }
    }
    let extra_parents: Vec<GroupSource<'_>> = ancestor_owned
        .iter()
        .map(|(form, parent, own)| GroupSource {
            form,
            parent: parent.as_ref().map(|(p, o)| (p.as_str(), *o)),
            own_disabled: *own,
        })
        .collect();
    let mut index =
        build_with_ancestors(&layer_name, game.id(), &inputs, &referenced, &extra_parents);
    // The readability turn of each map, and the start map's in the header,
    // only when some map is turned: the file is otherwise as it was.
    for map in maps.iter().filter(|m| m.world_yaw_deg != 0.0) {
        for entry in index.maps.iter_mut().filter(|e| e.stem == map.stem) {
            entry.world_yaw_deg = Some(map.world_yaw_deg);
        }
    }
    if maps.iter().any(|m| m.world_yaw_deg != 0.0) {
        index.world_yaw_deg = maps.first().map(|m| m.world_yaw_deg);
    }
    for map in maps.iter().filter(|m| m.district.is_some()) {
        for entry in index.maps.iter_mut().filter(|e| e.stem == map.stem) {
            entry.district = map.district.clone();
        }
    }
    for map in maps
        .iter()
        .filter(|m| m.pocket.is_some() || m.hub.is_some())
    {
        for entry in index.maps.iter_mut().filter(|e| e.stem == map.stem) {
            entry.pocket = map.pocket.clone();
            entry.hub = map.hub.clone();
        }
    }
    // The layer's other maps (the stubs standing in for interiors outside
    // the build) are listed too: they place no source reference.
    let stubs: Vec<&WrittenMap> = written
        .iter()
        .filter(|w| !maps.iter().any(|m| m.stem == w.stem))
        .collect();
    if !stubs.is_empty() {
        for stub in &stubs {
            index.maps.push(MapEntry {
                stem: stub.stem.clone(),
                file: format!("maps/{}.map", stub.stem),
                number: stub.number,
                world_yaw_deg: None,
                district: None,
                pocket: None,
                hub: None,
            });
        }
        index.notes.push(format!(
            "{} stub map{} place no source reference",
            stubs.len(),
            if stubs.len() == 1 { "" } else { "s" }
        ));
        index.sort();
    }
    add_markers(&mut index, maps);
    name_the_goods(&mut index, &written, rounds);
    if let Some(records) = records.filter(|_| index.placed.iter().any(copy_of_nobody)) {
        let people = records.placed_people().map_err(|e| fail(FILE_NAME, e))?;
        name_the_homeless(&mut index, &people);
    }
    // Last, so that nothing above takes a line of it for a thing of a map.
    let sources: Vec<(&str, String, Shows)> = maps
        .iter()
        .filter_map(|m| {
            m.shows
                .clone()
                .map(|(source, shows)| (m.stem, source, shows))
        })
        .collect();
    if let Some(records) = records.filter(|_| !sources.is_empty()) {
        let people = records.placed_people().map_err(|e| fail(FILE_NAME, e))?;
        missing_people(&mut index, &people, &sources);
    }
    let facts = stage_facts(maps);
    let facts_path = out.join(FACTS_FILE);
    std::fs::write(&facts_path, facts.to_text()).map_err(|e| fail(FACTS_FILE, e))?;
    write(out, &index)
}

/// Names what the merchants on a round carry ([`PlacedRef::goods`]): each has
/// one stock, whichever of his copies the player trades with.
fn name_the_goods(index: &mut PlacementIndex, written: &[WrittenMap], rounds: &BTreeSet<String>) {
    for person in &mut index.placed {
        let who = person.presence_of.as_ref().or(person.reference.as_ref());
        if !person.critter || !who.is_some_and(|w| rounds.contains(w)) {
            continue;
        }
        let map = written.iter().find(|m| m.stem == person.map);
        let object = map.and_then(|m| m.objects.iter().find(|o| Some(o.id) == person.object_id));
        if let Some(object) = object {
            person.goods.clone_from(&object.goods);
        }
    }
}

/// A presence copy of which no built map says what it is a copy of.
fn copy_of_nobody(p: &PlacedRef) -> bool {
    p.presence_of.is_some() && p.base.is_none()
}

/// The presence copies of people whose own cell no map builds (contracts
/// 14.95): who they are is in the records alone. Without its base a copy
/// runs its person's program and never learns whom it stands for, so it
/// stays hidden for good. Copies the records do not know either are counted
/// in a note.
pub fn name_the_homeless(index: &mut PlacementIndex, people: &[mir::PlacedPerson]) {
    let known: BTreeMap<String, &mir::PlacedPerson> =
        people.iter().map(|p| (p.form.to_string(), p)).collect();
    let mut unknown = 0usize;
    for copy in index.placed.iter_mut().filter(|p| copy_of_nobody(p)) {
        let person = copy.presence_of.as_ref().and_then(|of| known.get(of));
        let Some((person, base)) = person.and_then(|p| Some((p, p.base.as_ref()?))) else {
            unknown += 1;
            continue;
        };
        copy.editor_id = person.editor_id.clone();
        copy.base = Some(base.to_string());
        copy.base_kind = person.base_sig.clone();
        copy.base_editor_id = person.base_editor_id.clone();
    }
    if unknown > 0 {
        index.notes.push(format!(
            "{unknown} presence copies of people no record names: they stay hidden"
        ));
    }
}

/// The references a script, quest or package points at
/// (`mir::Records::referenced_refs`), for [`write_for_stage`]; empty, with
/// the reason, when the MIR cannot say (an extract older than records
/// revision 1).
pub fn referenced_of(mir: &mir::Mir) -> (BTreeSet<mir::FormKey>, Option<String>) {
    let _t = crate::timings::span("references scripts, quests and packages name");
    match mir.records().and_then(|r| r.referenced_refs()) {
        Ok(set) => (set, None),
        Err(e) => (BTreeSet::new(), Some(e.to_string())),
    }
}

/// Whether `<out>/map-placements.json` is there and of this schema, and
/// `<out>/map-sim.json` beside it: the map stage reuses its output only
/// then (a run from before task T9 has no facts file and no markers, and
/// is made again).
pub fn is_current(out: &Path) -> bool {
    matches!(read(out), Ok(Some(index)) if index.origin == Origin::Stage)
        && matches!(read_facts(out), Ok(Some(_)))
}

// ---- The fallback ------------------------------------------------------------

/// Makes what it can of the index from the written maps alone.
///
/// Every critter, door and container or item with an inventory becomes a
/// [`PlacedRef`] with its map, elevation, hex, object id, PID, hidden flag
/// and (critters) team and AI packet; the form keys, bases and enable
/// parents are absent. An item lying on the ground with no inventory is
/// listed as an item, a container with room for contents as a container;
/// both are guesses from the object alone. Terminals and other scenery
/// cannot be told apart and are not listed. `unplaced` is empty.
///
/// When `out` is given, `features/<stem>.json` is read for the people the
/// map stage listed on an interior map: a critter on the listed hex gets
/// that person's reference.
pub fn reconstruct(
    layer_dir: &Path,
    out: Option<&Path>,
    game: &str,
) -> Result<PlacementIndex, PlacementError> {
    let (layer_name, written) = read_written_maps(layer_dir)?;
    let mut index = PlacementIndex {
        schema_version: SCHEMA_VERSION,
        origin: Origin::Reconstructed,
        layer: layer_name,
        game: game.to_owned(),
        world_yaw_deg: None,
        maps: Vec::new(),
        placed: Vec::new(),
        unplaced: Vec::new(),
        triggers: Vec::new(),
        markers: Vec::new(),
        notes: vec![
            "reconstructed from the written maps: no references, bases or enable parents, and \
             the kinds are read off the objects"
                .to_owned(),
        ],
    };
    for map in &written {
        index.maps.push(MapEntry {
            stem: map.stem.clone(),
            file: format!("maps/{}.map", map.stem),
            number: map.number,
            world_yaw_deg: None,
            district: None,
            pocket: None,
            hub: None,
        });
        let people = out.map(|o| people_of(o, &map.stem)).unwrap_or_default();
        for object in &map.objects {
            let kind = if object.critter {
                PlacedKind::Critter
            } else if object.door {
                PlacedKind::Door
            } else if object.holds_items {
                PlacedKind::Container
            } else if object.pid >> 24 == 0 {
                PlacedKind::Item
            } else {
                continue;
            };
            let named: Vec<&String> = people
                .iter()
                .filter(|(hex, _)| *hex == object.hex)
                .map(|(_, reference)| reference)
                .collect();
            let reference = match (kind, named.as_slice()) {
                (PlacedKind::Critter, [one]) => Some((*one).clone()),
                _ => None,
            };
            index.placed.push(PlacedRef {
                map: map.stem.clone(),
                map_number: map.number,
                elevation: object.elevation,
                hex: object.hex,
                object_id: Some(object.id),
                pid: Some(object.pid),
                kind,
                critter: object.critter,
                reference,
                hidden: object.hidden,
                team: object.team,
                ai_packet: object.ai_packet,
                body: object.body,
                ..PlacedRef::default()
            });
        }
    }
    index.sort();
    Ok(index)
}

/// `(hex, reference)` of the people `features/<stem>.json` lists; empty
/// when the file is absent or has none.
fn people_of(out: &Path, stem: &str) -> Vec<(i32, String)> {
    let path = out.join("features").join(format!("{stem}.json"));
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    value
        .get("people")
        .and_then(|p| p.as_array())
        .map(|people| {
            people
                .iter()
                .filter_map(|p| {
                    Some((
                        i32::try_from(p.get("hex")?.as_i64()?).ok()?,
                        p.get("reference")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A marker on the rim goes to the nearest hex further in that people
    /// come to, on its own elevation; one of the map's own on an island
    /// stays on the island; every other marker stays where it is.
    /// A facts file written before the hatches were found is read as one
    /// with none, and a map without one is written as before.
    #[test]
    fn facts_without_stair_doors_are_read() {
        let old = r#"{"schema_version":1,"maps":[{"stem":"a","interior":true,"walkable":[]}]}"#;
        let mut facts = StageFacts::from_text(old).unwrap();
        assert!(facts.maps[0].stair_doors.is_empty());
        assert!(!facts.to_text().contains("stair_doors"));
        facts.maps[0].stair_doors.push(ExitFact {
            door: "test.esm:000001".to_owned(),
            elevation: 1,
            hex: 20_100,
            to: "a".to_owned(),
            grids: vec![20_102],
        });
        assert_eq!(StageFacts::from_text(&facts.to_text()).unwrap(), facts);
    }

    #[test]
    fn a_marker_on_the_rim_moves_in_and_no_other_does() {
        let row = 50 * 200;
        let spot = |elevation: u8, column: i32| MarkerSpot {
            reference: format!("t.esm:{column:06x}"),
            elevation,
            hex: row + column,
        };
        // The entrance's ground ends at column 190; an island of three hexes
        // reaches the rim. The rim's hex on elevation 1 hangs on nothing.
        let mask = |columns: &[i32]| {
            let mut mask = vec![false; 40_000];
            for column in (150..=190).chain(columns.iter().copied()) {
                mask[(row + column) as usize] = true;
            }
            mask
        };
        let walkable = [mask(&[196, 197, 198, 199]), mask(&[]), vec![false; 40_000]];
        let reached: Vec<Vec<bool>> = walkable
            .iter()
            .map(|mask| map_builder::walk::reached_ground(mask, &[row + 160]))
            .collect();
        let moved = |own: bool| -> Vec<i32> {
            let mut spots = [
                spot(0, 199),
                spot(1, 199),
                // No ground on this elevation: it stays.
                spot(2, 199),
                // One column in is no rim, walkable or not.
                spot(0, 198),
                spot(1, 195),
            ];
            off_the_rim(spots.iter_mut(), own, &walkable, &reached);
            spots.iter().map(|s| s.hex - row).collect()
        };
        assert_eq!(moved(true), [198, 190, 199, 198, 195]);
        assert_eq!(moved(false), [190, 190, 199, 198, 195]);
    }

    /// A box covers the hexes its own footprint touches, turned clockwise
    /// by its yaw, and no walker steps over it, however thin it is.
    #[test]
    fn a_box_covers_its_footprint_and_nothing_steps_over_it() {
        use map_builder::walk::{Frame, neighbours};
        let projection =
            foundry_render::Projection::new(&foundry_render::Calibration::default()).unwrap();
        let window = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = Frame::new(&window, &projection).unwrap();
        let at = |hex: i32| frame.source_of_tile(frame.hex_centre_tile(hex).unwrap());
        let one = {
            let (a, b) = (at(20100), at(20300));
            (a[0] - b[0]).hypot(a[1] - b[1])
        };
        let middle = at(20100).map(|v| v as f32);
        for step in 0..12 {
            let yaw = step as f32 * std::f32::consts::PI / 12.0;
            for half in [[600.0_f32, 5.0], [300.0, 200.0], [1.0, 1.0]] {
                let bounds = TriggerBounds {
                    shape: "box",
                    half: [half[0], half[1], 100.0],
                };
                let sides = project_box(&frame, middle, yaw, 1.0, bounds).unwrap();
                let radius = project_trigger(&frame, middle, yaw, 1.0, bounds).unwrap() as i32;
                let (sin, cos) = f64::from(yaw).sin_cos();
                let local = |hex: i32| {
                    let p = at(hex);
                    let (dx, dy) = (p[0] - f64::from(middle[0]), p[1] - f64::from(middle[1]));
                    [dx * cos - dy * sin, dx * sin + dy * cos]
                };
                let mut covered = BTreeSet::new();
                for hex in 0..40_000 {
                    let [x, y] = local(hex);
                    let (ox, oy) = (x.abs() - f64::from(half[0]), y.abs() - f64::from(half[1]));
                    if sides.covers(hex) {
                        covered.insert(hex);
                        assert!(ox.max(oy) < one * 0.8, "{hex} is off the box, yaw {yaw}");
                    } else {
                        assert!(ox.max(oy) > 0.0, "{hex} lies in the box, yaw {yaw}");
                    }
                }
                assert!(covered.contains(&20100));
                // From one long side to the other, within the box's length:
                // no two neighbouring hexes free of it.
                for hex in 0..40_000 {
                    let [x, y] = local(hex);
                    if covered.contains(&hex) || x.abs() > f64::from(half[0]) || y > 0.0 {
                        continue;
                    }
                    for next in neighbours(hex) {
                        let [nx, ny] = local(next);
                        assert!(
                            covered.contains(&next) || nx.abs() > f64::from(half[0]) || ny < 0.0,
                            "a step from {hex} to {next} passes the box, yaw {yaw}"
                        );
                    }
                }
                assert!(radius >= 0);
            }
        }
    }

    #[test]
    fn grouped_pure_marker_skip_is_emitted_while_grouped_scenery_is_left_out() {
        let mut index = PlacementIndex {
            schema_version: SCHEMA_VERSION,
            origin: Origin::Stage,
            layer: "test".to_owned(),
            game: "fallout3".to_owned(),
            maps: vec![MapEntry {
                stem: "harbor".to_owned(),
                file: "maps/harbor.map".to_owned(),
                number: 70,
                world_yaw_deg: None,
                district: None,
                pocket: None,
                hub: None,
            }],
            unplaced: vec![
                UnplacedRef {
                    map: "harbor".to_owned(),
                    reference: "p.esm:000001".to_owned(),
                    kind: PlacedKind::Scenery,
                    editor_id: Some("GroupedArrivalMarker".to_owned()),
                    base: Some("b.esm:00003b".to_owned()),
                    base_kind: Some("STAT".to_owned()),
                    base_editor_id: Some("XMarkerHeading".to_owned()),
                    enable_parent: None,
                    group: Some(GroupInfo {
                        root: "p.esm:000099".to_owned(),
                        opposite: false,
                        initially_enabled: false,
                    }),
                    initially_disabled: false,
                    lock: None,
                    linked_ref: None,
                    reason: UnplacedReason::Skipped,
                    detail: Some("slicer: model matches skip pattern \"marker\"".to_owned()),
                },
                UnplacedRef {
                    map: "harbor".to_owned(),
                    reference: "p.esm:000002".to_owned(),
                    kind: PlacedKind::Scenery,
                    editor_id: Some("GroupedPropScenery".to_owned()),
                    base: Some("b.esm:000040".to_owned()),
                    base_kind: Some("STAT".to_owned()),
                    base_editor_id: Some("PropStatic".to_owned()),
                    enable_parent: None,
                    group: Some(GroupInfo {
                        root: "p.esm:000099".to_owned(),
                        opposite: false,
                        initially_enabled: false,
                    }),
                    initially_disabled: false,
                    lock: None,
                    linked_ref: None,
                    reason: UnplacedReason::Skipped,
                    detail: Some("slicer: no mesh".to_owned()),
                },
                // The same base, skipped for being disabled (contracts 14.222).
                UnplacedRef {
                    map: "harbor".to_owned(),
                    reference: "p.esm:000003".to_owned(),
                    kind: PlacedKind::Scenery,
                    editor_id: Some("DisabledMarker".to_owned()),
                    base: Some("b.esm:00003b".to_owned()),
                    base_kind: Some("STAT".to_owned()),
                    base_editor_id: Some("XMarkerHeading".to_owned()),
                    enable_parent: None,
                    group: Some(GroupInfo {
                        root: "p.esm:000003".to_owned(),
                        opposite: false,
                        initially_enabled: false,
                    }),
                    initially_disabled: true,
                    lock: None,
                    linked_ref: None,
                    reason: UnplacedReason::Skipped,
                    detail: Some("slicer: initially disabled".to_owned()),
                },
            ],
            ..PlacementIndex::default()
        };

        let stage = StageMap {
            stem: "harbor",
            references: &[],
            objects: &[],
            skipped_critters: &[],
            skipped: Vec::new(),
            copies: Vec::new(),
            triggers: Vec::new(),
            mines: BTreeMap::new(),
            from_outside: Vec::new(),
            hostile: BTreeSet::new(),
            key_pids: BTreeMap::new(),
            originals: BTreeMap::new(),
            positions: vec![
                MarkerSpot {
                    reference: "p.esm:000001".to_owned(),
                    elevation: 0,
                    hex: 12_345,
                },
                MarkerSpot {
                    reference: "p.esm:000002".to_owned(),
                    elevation: 0,
                    hex: 12_346,
                },
                MarkerSpot {
                    reference: "p.esm:000003".to_owned(),
                    elevation: 0,
                    hex: 12_347,
                },
            ],
            outside: Vec::new(),
            interior: false,
            walkable: Vec::new(),
            exits: Vec::new(),
            world_grids: Vec::new(),
            stair_doors: Vec::new(),
            cells: Vec::new(),
            items: BTreeMap::new(),
            made: Vec::new(),
            world_yaw_deg: 0.0,
            district: None,
            pocket: None,
            hub: None,
            shows: None,
        };

        add_markers(&mut index, &[stage]);

        assert_eq!(index.markers.len(), 2, "{:?}", index.markers);
        assert_eq!(index.markers[1].reference, "p.esm:000003");
        assert_eq!(index.markers[0].reference, "p.esm:000001");
        assert_eq!(index.markers[0].hex, 12_345);
        assert_eq!(index.markers[0].source, MarkerSource::Cell);
        assert!(
            index
                .notes
                .iter()
                .any(|n| n.contains("2 markers") && n.contains("1 unplaced group members left out")),
            "{:?}",
            index.notes
        );
    }

    #[test]
    fn cross_cell_disabled_parent_via_ancestors_keeps_opposite_child_enabled() {
        let mut base_door = SourceRef {
            reference: "base.esm:000010".to_owned(),
            base: Some("base.esm:000001".to_owned()),
            base_kind: Some("DOOR".to_owned()),
            enable_parent: Some(EnableParent {
                reference: "dlc.esm:000099".to_owned(),
                opposite: true,
            }),
            ..SourceRef::default()
        };
        base_door.initially_disabled = false;
        let dlc_door = SourceRef {
            reference: "dlc.esm:000020".to_owned(),
            base: Some("base.esm:000001".to_owned()),
            base_kind: Some("DOOR".to_owned()),
            enable_parent: Some(EnableParent {
                reference: "dlc.esm:000099".to_owned(),
                opposite: false,
            }),
            initially_disabled: false,
            ..SourceRef::default()
        };
        let refs = vec![base_door, dlc_door];
        let objects = vec![
            ObjectSpot {
                reference: "base.esm:000010".to_owned(),
                elevation: 0,
                id: 1,
                hex: 20_000,
                pid: 0x0200_0001,
                closes: None,
            },
            ObjectSpot {
                reference: "dlc.esm:000020".to_owned(),
                elevation: 0,
                id: 2,
                hex: 20_000,
                pid: 0x0200_0001,
                closes: None,
            },
        ];
        let written = vec![
            WrittenObject {
                elevation: 0,
                hex: 20_000,
                id: 1,
                pid: 0x0200_0001,
                critter: false,
                door: true,
                exit_grid: false,
                holds_items: false,
                hidden: false,
                locked: false,
                team: None,
                ai_packet: None,
                body: false,
                goods: Vec::new(),
            },
            WrittenObject {
                elevation: 0,
                hex: 20_000,
                id: 2,
                pid: 0x0200_0001,
                critter: false,
                door: true,
                exit_grid: false,
                holds_items: false,
                hidden: true,
                locked: false,
                team: None,
                ai_packet: None,
                body: false,
                goods: Vec::new(),
            },
        ];
        let map = MapInput {
            stem: "gate",
            number: 151,
            references: &refs,
            objects: &objects,
            skipped: &[],
            written: &written,
            copies: &[],
            triggers: &[],
            hostile: &BTreeSet::new(),
            key_pids: &BTreeMap::new(),
        };
        let ancestors = [GroupSource {
            form: "dlc.esm:000099",
            parent: None,
            own_disabled: true,
        }];
        let index = build_with_ancestors("test", "fo3", &[map], &BTreeSet::new(), &ancestors);
        let base_g = index
            .placed
            .iter()
            .find(|p| p.reference.as_deref() == Some("base.esm:000010"))
            .and_then(|p| p.group.as_ref())
            .expect("base door group");
        let dlc_g = index
            .placed
            .iter()
            .find(|p| p.reference.as_deref() == Some("dlc.esm:000020"))
            .and_then(|p| p.group.as_ref())
            .expect("dlc door group");
        assert!(
            base_g.initially_enabled,
            "opposite child of disabled parent starts enabled"
        );
        assert!(
            !dlc_g.initially_enabled,
            "same-sense child of disabled parent starts disabled"
        );
    }
}
