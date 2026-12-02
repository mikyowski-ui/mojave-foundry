//! Town-map hubs: one source exterior of stacked levels (a town of decks
//! over a crater floor) built as single-elevation "pocket" maps and the
//! interiors entered from them, joined by the engine's town map instead of
//! stairs (`docs/contracts.md` section 12.6).
//!
//! # The engine's model
//!
//! A city has up to [`MAX_ENTRANCES`] entrances, each a known flag, a
//! marker position on the town picture, a destination map (by its
//! `lookup_name`), an elevation, a hex and a facing. An exit grid holding
//! map -1 opens the current city's town map; choosing an entrance loads its
//! map at its hex. A marker's label is its destination map's
//! `lookup_name`, so two entrances into one map share a label: here every
//! map has one entrance.
//!
//! # What the caller computes and calls
//!
//! Everything is plain data; the builder never reads the converter.
//!
//! 1. **The facts.** One [`HubInput`] per hub exterior: per level its
//!    walkable samples (the levels pass's masks as
//!    [`crate::districts::WalkSamples`] points) and mean height; the level
//!    crossings ([`HubCrossing::from_split`] of the source's
//!    [`crate::levels::LevelSplit`]); every teleport door of the exterior
//!    ([`HubDoor`], level by `LevelSplit::level_of_point`); every named
//!    person, creature and quest- or script-referenced object
//!    ([`HubContent`]); named landmarks ([`HubLandmark`], optional); and
//!    the interiors the layer builds with their own teleport doors
//!    ([`HubInterior`]).
//! 2. **The plan.** [`plan_hub`] with a label measure (the engine's label
//!    font, in pixels): a [`HubPlan`]. It decides which levels become
//!    pockets, what every door becomes, the exit patches, the entrances
//!    and their labels, and a first reachability table on the samples.
//! 3. **The maps.** One [`crate::MapInput`] per pocket
//!    ([`HubPlan::pockets`], stem [`PocketPlan::stem`]): the source's
//!    cells, the pocket level's [`crate::ExteriorLevel`] on elevation 0
//!    alone, its own window, and `BuildOptions::hub =
//!    Some(plan.pocket_build(level))`; one per hub interior as today with
//!    `BuildOptions::hub = Some(plan.interior_build(stem))`. No
//!    [`crate::StairLink`] between pockets. `LayerOptions::link_doors`
//!    must be on.
//! 4. **The build.** [`crate::build_layer`] applies each
//!    [`HubMapBuild`] (rules below) and reports [`crate::BuiltMap::hub`].
//! 5. **The account.** [`HubPlan::finish`] over the built maps: the final
//!    entrances (map number, hex, facing, marker anchor) for the city
//!    table, every exit, and the reachability table on the written grids;
//!    [`HubReport::to_markdown`].
//!
//! # The rules
//!
//! - **Pockets.** A level is built when it has walkable samples and holds
//!   active content: a named person ([`ContentKind::Person`]), a quest- or
//!   script-referenced object, a teleport door into an interior the layer
//!   builds, or a portal (a way out of the hub: its front gate). Creatures
//!   alone do not make a level active. Every other level is skipped, with
//!   the reason.
//! - **Ownership.** Every door, content and landmark reference belongs to
//!   its level. On a pocket a placement of a reference owned by another
//!   level is dropped when it is a door, container, item, an interactive
//!   or hidden reference, or listed in [`PocketBuild::exclusive`]; other
//!   scenery of another level stays as drawn context. A critter owned by
//!   another level is not placed. A reference no level owns is placed as
//!   the elevation's run gives it.
//! - **Exits** (exit grids holding map -1, the town map):
//!   (a) the crossings between two built pockets with the most contact
//!   points, at most [`MAX_CROSSING_EXITS`] per pair, are one patch on
//!   each side: the stair rule's landing grids (one to four hexes) at the
//!   crossing's point on that side, turned towards the other side; the
//!   other crossings and a crossing into a skipped level get no exit and
//!   are reported;
//!   (b) every teleport door of a hub interior that leads to the hub's
//!   exterior (or out of the hub) has its door grids (the walkable hexes
//!   in front of it, as any door's) open the town map, the door kept;
//!   (c) a pocket's door into a built interior is an ordinary door link
//!   that loads the interior; a door into an interior that is not built
//!   keeps its stub map (as every exterior door does); a door of an
//!   interior into another interior that is not built stays inert (listed
//!   as today);
//!   (c') a hub interior none of whose doors out finds a walkable hex for
//!   its grids gets a town-map exit at its entrance (landing grids there),
//!   so that no interior is a trap;
//!   (d) a portal (a teleport door whose destination is outside the hub)
//!   opens the town map through its door grids; when its placement is
//!   missing the grids are the landing grids at its source position,
//!   turned towards the pocket's focus, and the map's report says the
//!   portal has no object.
//! - **Entrances.** One per pocket, then one per interior holding a named
//!   person or quest content, then one per other interior, at most
//!   [`MAX_ENTRANCES`]; the rest are listed as dropped. A pocket's arrival
//!   is sought near (in priority) its portal, its door into the most
//!   active built interior, its first named person, its first quest or
//!   script object, its crossing with the most contact points, else its
//!   focus; an interior's near the partner of its main exterior door (the
//!   lowest-level door into it, ties by reference). The builder takes it
//!   as the map's own entrance (`entrance_near`, largest component, no
//!   exit grid, no arrival), so the city table and `data/maps.txt` agree.
//!   It faces the hex the target falls on. The marker anchor is a pocket's
//!   arrival target at its height (pockets stacked over one crater share
//!   their focus, so markers there would sit on each other), an
//!   interior's main exterior door position (one entered only from other
//!   interiors: the main door of the nearest interior up that chain with
//!   one, breadth first; else an exterior door into a room the layer does
//!   not build that a door of the chain also leads to, lowest level, then
//!   reference).
//! - **Labels** ([`shorten`]): an interior's display name, else its stem;
//!   a pocket arrived at through the way into the hub (its portal) is
//!   `"<hub> Entrance"`; another `"<hub> <feature>"` with its most
//!   prominent feature (the heaviest named landmark on the level, else the
//!   name of the most active built interior only this pocket leads into,
//!   as `"<generic> by <name>"`: an interior entered from two pockets
//!   names neither), kept only when it fits with every word whole (the
//!   hub's name may go), else
//!   `"<hub> <generic>"`, where the generic term is by rank among the built
//!   pockets: lowest `Ground`, highest of three or more `Top`, the others
//!   `Upper`. Each is shortened by [`shorten`] until it fits
//!   [`LABEL_PIXELS`] (falling back to the generic word, then the map's
//!   stem in title case), made unique case folded within the hub and
//!   against [`HubInput::reserved_labels`] (`" 2"`, `" 3"`, ...), and
//!   checked by [`label_error`]: 1 to 64 printable ASCII characters, none
//!   of [`LABEL_REFUSED`], no space at an end. Spaces, apostrophes and
//!   digits round-trip through `data/maps.txt` and a `city.txt` entrance
//!   (tests). A plan whose label cannot meet this is refused.
//! - **Stems.** The lowest pocket takes the source's stem; a higher one the
//!   source's stem cut to leave room for its suffix, the level's digit
//!   (`megaton1`, `rc1`), then the digit and a letter `a` to `z`. A
//!   candidate is skipped when it is not a map stem, has a stub map's shape
//!   (`<head>_<NNN>`), is another map's ([`HubInput::other_stems`], the
//!   interiors) or an earlier pocket's, or has the head of another map's
//!   stub-shaped stem; each skip is noted ([`PocketPlan::stem_note`]).
//!   Pockets sharing the source's first four letters share its stub
//!   numbering, so their stubs never collide.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::levels::LevelSplit;
use crate::walk::HEXES;

/// The exit-grid destination that opens the current city's town map.
pub const TOWN_MAP: i32 = -1;
/// The engine's entrance limit per city.
pub const MAX_ENTRANCES: usize = 32;
/// The most crossings between one pair of pockets that get town-map exits:
/// no cap (owner decision 2026-11-30: wherever the pocket's ground ends at a
/// way up there is a visible exit; a crossing's patch stands at the pocket's
/// edge, turned towards the other level).
pub const MAX_CROSSING_EXITS: usize = usize::MAX;
/// The widest label the town map shows, in pixels of its label font.
pub const LABEL_PIXELS: u32 = 164;
/// A content reference is reached on the samples when a reached sample
/// lies within this many spacings of it.
const REACH_SPACINGS: f64 = 1.6;

/// One level of the hub exterior.
#[derive(Debug, Clone, PartialEq)]
pub struct HubLevel {
    pub level: u8,
    /// Walkable points of the level, source space after the yaw (one per
    /// walkable hex of the levels pass).
    pub samples: Vec<[f64; 2]>,
    /// The level's mean surface height (the marker anchor's height).
    pub height: f32,
}

/// A former stair or ramp between two levels.
#[derive(Debug, Clone, PartialEq)]
pub struct HubCrossing {
    pub label: String,
    /// Lower level first, with each side's point on its own level.
    pub levels: [u8; 2],
    pub points: [[f32; 3]; 2],
    /// Contact points it was made from (its size).
    pub contacts: usize,
}

impl HubCrossing {
    /// The crossings of a level split ([`LevelSplit::links`]).
    pub fn from_split(split: &LevelSplit) -> Vec<Self> {
        split
            .links
            .iter()
            .map(|l| HubCrossing {
                label: l.label.clone(),
                levels: l.levels,
                points: l.points,
                contacts: l.contacts,
            })
            .collect()
    }
}

/// A teleport door of the hub exterior.
#[derive(Debug, Clone, PartialEq)]
pub struct HubDoor {
    pub reference: String,
    pub level: u8,
    pub position: [f32; 3],
    /// The destination cell's form key and whether it is an interior.
    pub target_cell: String,
    pub target_interior: bool,
    /// The partner door's form key (the destination side).
    pub partner: Option<String>,
}

/// What a content reference is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContentKind {
    /// A named person (an actor with a name).
    Person,
    Creature,
    /// A reference a quest names (an objective target, a quest script's
    /// reference).
    Quest,
    /// A reference a script names.
    Script,
}

impl ContentKind {
    fn label(self) -> &'static str {
        match self {
            ContentKind::Person => "person",
            ContentKind::Creature => "creature",
            ContentKind::Quest => "quest object",
            ContentKind::Script => "script object",
        }
    }
    fn active(self) -> bool {
        self != ContentKind::Creature
    }
}

/// A person, creature or quest- or script-referenced object of the
/// exterior.
#[derive(Debug, Clone, PartialEq)]
pub struct HubContent {
    pub reference: String,
    pub name: String,
    pub kind: ContentKind,
    pub level: u8,
    pub position: [f32; 3],
}

/// A named landmark (a reference with a display name) that can name a
/// pocket.
#[derive(Debug, Clone, PartialEq)]
pub struct HubLandmark {
    pub reference: String,
    pub name: String,
    pub level: u8,
    pub position: [f32; 3],
    /// Larger is more prominent (its footprint, say).
    pub weight: f64,
}

/// A teleport door of a hub interior.
#[derive(Debug, Clone, PartialEq)]
pub struct HubInteriorDoor {
    pub reference: String,
    pub position: [f32; 3],
    pub target_cell: String,
    pub target_interior: bool,
}

/// An interior the layer builds.
#[derive(Debug, Clone, PartialEq)]
pub struct HubInterior {
    pub stem: String,
    /// Its cells' form keys.
    pub cells: Vec<String>,
    /// The cell's display name.
    pub name: Option<String>,
    pub doors: Vec<HubInteriorDoor>,
    /// Named people and quest or script references inside.
    pub people: usize,
    pub quest: usize,
}

/// Everything [`plan_hub`] reads.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HubInput {
    /// The hub's display name (the city's `area_name`).
    pub name: String,
    /// The source exterior map's stem (1 to 8 characters).
    pub stem: String,
    /// The exterior cells the pockets are built from (form keys).
    pub exterior_cells: BTreeSet<String>,
    pub levels: Vec<HubLevel>,
    /// Source units between neighbouring samples.
    pub spacing: f64,
    pub crossings: Vec<HubCrossing>,
    pub doors: Vec<HubDoor>,
    pub content: Vec<HubContent>,
    pub landmarks: Vec<HubLandmark>,
    pub interiors: Vec<HubInterior>,
    /// Every other map stem of the layer (not this source's pockets; the
    /// interiors' stems are added from [`HubInput::interiors`]).
    pub other_stems: BTreeSet<String>,
    /// The lookup names the layer's map table already holds (the base
    /// table's): no label may equal one, case folded.
    pub reserved_labels: BTreeSet<String>,
}

/// What a teleport door of the exterior becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoorFate {
    /// A door link into the built interior with this stem.
    Interior(String),
    /// A stub map, as every exterior door into an interior outside the
    /// build.
    Stub,
    /// A teleport to the hub's own exterior: opens the town map.
    Town,
    /// A way out of the hub: opens the town map, kept as an object.
    Portal,
    /// Its level is not built.
    LevelSkipped,
}

/// One exterior door and what it becomes.
#[derive(Debug, Clone, PartialEq)]
pub struct DoorPlan {
    pub reference: String,
    pub level: u8,
    pub fate: DoorFate,
}

/// One built level.
#[derive(Debug, Clone, PartialEq)]
pub struct PocketPlan {
    pub level: u8,
    pub stem: String,
    pub label: String,
    /// The centre of its samples' box (source space) and the level height.
    pub focus: [f64; 2],
    pub height: f32,
    pub samples: usize,
    /// Why it is built: its active content, by kind and count.
    pub active: Vec<String>,
    /// Where its arrival is sought, and what that is.
    pub entrance_target: [f64; 2],
    pub entrance_from: String,
    /// Why the stem is not the first choice, when it is not.
    pub stem_note: Option<String>,
}

/// A level that is not built.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedLevel {
    pub level: u8,
    pub reason: String,
}

/// One side of a crossing between two built pockets.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitPatch {
    pub level: u8,
    pub crossing: String,
    pub point: [f32; 3],
    /// The other side's point (the grids' direction) and level.
    pub toward: [f32; 3],
    pub other_level: u8,
}

/// One hub interior.
#[derive(Debug, Clone, PartialEq)]
pub struct InteriorPlan {
    pub stem: String,
    pub label: String,
    /// Its doors that open the town map (to the hub's exterior, or out).
    pub town_doors: Vec<String>,
    /// Its doors into other built interiors (ordinary links).
    pub linked_doors: Vec<String>,
    /// Its doors into interiors that are not built (inert, as today).
    pub inert_doors: Vec<String>,
    /// The exterior door that is its main door, and its position.
    pub main_door: Option<(String, [f32; 3])>,
    /// Where its arrival is sought (the main door's partner inside).
    pub entrance_near: Option<[f32; 2]>,
    pub active: bool,
}

/// A way out of the hub.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalPlan {
    pub reference: String,
    /// The map it stands on (a pocket's or an interior's stem).
    pub map: String,
    pub position: [f32; 3],
    pub target_cell: String,
}

/// What an entrance arrives on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntranceKind {
    Pocket(u8),
    Interior,
}

/// One town-map entrance, as planned.
#[derive(Debug, Clone, PartialEq)]
pub struct EntrancePlan {
    pub stem: String,
    pub label: String,
    pub kind: EntranceKind,
    /// The marker's anchor, source space.
    pub anchor: [f64; 3],
}

/// One content reference: where it lives and whether the samples reach it
/// from its pocket's arrival target.
#[derive(Debug, Clone, PartialEq)]
pub struct ContentPlan {
    pub reference: String,
    pub name: String,
    pub kind: ContentKind,
    pub level: u8,
    /// Its pocket's stem, `None` when its level is not built.
    pub pocket: Option<String>,
    pub reached: Option<bool>,
}

/// What [`plan_hub`] decided.
#[derive(Debug, Clone, PartialEq)]
pub struct HubPlan {
    pub name: String,
    pub pockets: Vec<PocketPlan>,
    pub skipped: Vec<SkippedLevel>,
    pub patches: Vec<ExitPatch>,
    /// Crossings with a side on a skipped level: label and why.
    pub dead_crossings: Vec<(String, String)>,
    pub doors: Vec<DoorPlan>,
    pub portals: Vec<PortalPlan>,
    pub interiors: Vec<InteriorPlan>,
    pub entrances: Vec<EntrancePlan>,
    /// Entrances past [`MAX_ENTRANCES`], by stem.
    pub dropped_entrances: Vec<String>,
    pub content: Vec<ContentPlan>,
    /// Reference to level for every door, content and landmark.
    pub owner: BTreeMap<String, u8>,
    /// The exterior cells (doors into them open the town map).
    pub exterior_cells: BTreeSet<String>,
    /// Interior door reference to the level of the exterior door it is
    /// the partner of.
    pub partners: BTreeMap<String, u8>,
}

/// A pocket's own data for the builder ([`HubMapBuild::pocket`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PocketBuild {
    pub level: u8,
    /// Reference to the level that owns it.
    pub owner: BTreeMap<String, u8>,
    /// References dropped on every pocket but their own, whatever they are.
    pub exclusive: BTreeSet<String>,
}

/// A crossing's side for the builder.
#[derive(Debug, Clone, PartialEq)]
pub struct TownPatch {
    pub label: String,
    pub point: [f32; 3],
    pub toward: [f32; 3],
    /// The pocket(s) it crosses to (stems).
    pub leads_to: Vec<String>,
}

/// A portal's fallback position for the builder.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalPoint {
    pub reference: String,
    pub point: [f32; 3],
}

/// What one map of a hub needs from the builder ([`crate::BuildOptions::hub`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HubMapBuild {
    /// The hub's name: maps of one hub reach each other through the town
    /// map.
    pub hub: String,
    /// This map's town-map label, written as its `lookup_name` in
    /// `data/maps.txt`.
    pub label: String,
    /// `Some` on a pocket.
    pub pocket: Option<PocketBuild>,
    /// A teleport door whose destination is one of these cells opens the
    /// town map.
    pub town_cells: BTreeSet<String>,
    /// Door references that open the town map whatever their destination.
    pub town_doors: BTreeSet<String>,
    /// Portals: where to put town-map grids when the door has no placement.
    pub portals: Vec<PortalPoint>,
    /// Crossing sides (pockets).
    pub patches: Vec<TownPatch>,
    /// Per town-map door, the pocket(s) its partner stands on (stems).
    pub door_leads: BTreeMap<String, Vec<String>>,
    /// Where the map's entrance is sought (source space).
    pub entrance_near: Option<[f32; 2]>,
    /// What the entrance faces (source space).
    pub entrance_toward: Option<[f32; 2]>,
    /// The references whose reach the builder reports.
    pub content: Vec<String>,
}

/// What a town-map exit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TownExitKind {
    /// A former stair or ramp.
    Crossing,
    /// A teleport door into the hub's exterior.
    Door,
    /// A way out of the hub.
    Portal,
}

impl TownExitKind {
    fn label(self) -> &'static str {
        match self {
            TownExitKind::Crossing => "crossing",
            TownExitKind::Door => "door",
            TownExitKind::Portal => "portal",
        }
    }
}

/// A town-map exit as built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownExitReport {
    pub kind: TownExitKind,
    /// The crossing's label or the door's reference.
    pub from: String,
    pub elevation: u8,
    pub door_hex: Option<i32>,
    pub grid_hexes: Vec<i32>,
    /// The pocket(s) it crosses to: a crossing's other side, a door's
    /// partner's pocket; empty for a way out of the hub.
    pub leads_to: Vec<String>,
}

/// One content reference against the written grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentReach {
    pub reference: String,
    /// Where its first object stands, `None` when the map does not hold it.
    pub at: Option<(u8, i32)>,
    /// Whether a walk from the entrance reaches it (its hex or a
    /// neighbour), exit grids stepped on and not walked past.
    pub reached: bool,
}

/// What the builder made of a [`HubMapBuild`] ([`crate::BuiltMap::hub`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HubBuilt {
    pub hub: String,
    pub label: String,
    pub pocket: Option<u8>,
    pub town_exits: Vec<TownExitReport>,
    /// The entrance: elevation, hex, facing.
    pub entrance: Option<(u8, i32, u8)>,
    /// Patches and portals that got no grid, with why; portals without an
    /// object.
    pub notes: Vec<String>,
    /// Placements and critters of other levels left off this pocket.
    pub dropped: Vec<String>,
    pub content: Vec<ContentReach>,
}

/// One final entrance for the city table.
#[derive(Debug, Clone, PartialEq)]
pub struct CityEntrance {
    pub label: String,
    pub file: String,
    pub map_number: u32,
    pub elevation: u8,
    pub hex: i32,
    pub orientation: u8,
    pub anchor: [f64; 3],
}

/// One row of the reachability table.
#[derive(Debug, Clone, PartialEq)]
pub struct ReachRow {
    pub reference: String,
    pub name: String,
    pub kind: ContentKind,
    pub level: u8,
    pub map: Option<String>,
    pub at: Option<(u8, i32)>,
    pub reached: Option<bool>,
    pub note: String,
}

/// [`HubPlan::finish`]'s account.
#[derive(Debug, Clone, PartialEq)]
pub struct HubReport {
    pub name: String,
    pub pockets: Vec<PocketPlan>,
    pub skipped: Vec<SkippedLevel>,
    pub dead_crossings: Vec<(String, String)>,
    pub doors: Vec<DoorPlan>,
    pub interiors: Vec<InteriorPlan>,
    /// Per map: its stem and its exits.
    pub exits: Vec<(String, Vec<TownExitReport>)>,
    pub entrances: Vec<CityEntrance>,
    pub dropped_entrances: Vec<String>,
    pub reach: Vec<ReachRow>,
    pub notes: Vec<String>,
}

fn generic_term(rank: usize, count: usize) -> &'static str {
    match rank {
        0 => "Ground",
        r if count >= 3 && r + 1 == count => "Top",
        _ => "Upper",
    }
}

/// Words the label rule abbreviates, and the abbreviation.
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("Apartments", "Apts"),
    ("Apartment", "Apt"),
    ("Building", "Bldg"),
    ("Center", "Ctr"),
    ("Centre", "Ctr"),
    ("Department", "Dept"),
    ("Headquarters", "HQ"),
    ("International", "Intl"),
    ("Laboratory", "Lab"),
    ("Level", "Lvl"),
    ("Mount", "Mt"),
    ("North", "N"),
    ("South", "S"),
    ("East", "E"),
    ("West", "W"),
    ("Saint", "St"),
    ("Street", "St"),
    ("Station", "Stn"),
    ("Supply", "Sup"),
    ("Upper", "Up"),
    ("Lower", "Low"),
    ("Ground", "Gnd"),
];

/// Characters a label may not hold: the engine's Name rule refuses
/// `, ( ) = ;` in `data/maps.txt` (`vault_formats::fallout2::text::name`); a
/// `city.txt` entrance is a comma-separated list whose items are trimmed and
/// in which `(` `)` nest; `;` starts a comment in every table and `#` in the
/// record-line tables. Every other printable ASCII character (spaces,
/// apostrophes, digits) round-trips (tests).
pub const LABEL_REFUSED: &[char] = &[',', '(', ')', '=', ';', '#'];

/// Why `label` cannot be a `lookup_name` and a `city.txt` entrance's map
/// field, or `None`: 1 to 64 characters of printable ASCII, none of
/// [`LABEL_REFUSED`], no space at either end (the parsers trim it away),
/// no tab, CR or LF.
pub fn label_error(label: &str) -> Option<String> {
    let n = label.chars().count();
    if !(1..=64).contains(&n) {
        return Some(format!("{n} characters (1 to 64)"));
    }
    if let Some(c) = label.chars().find(|c| !(' '..='~').contains(c)) {
        return Some(format!("{c:?} is not printable ASCII"));
    }
    if let Some(c) = label.chars().find(|c| LABEL_REFUSED.contains(c)) {
        return Some(format!("{c:?} is refused by the map or city table"));
    }
    if label.starts_with(' ') || label.ends_with(' ') {
        return Some("a space at an end (the tables trim it)".into());
    }
    None
}

/// `name` made a label's raw text: refused and non-printable characters
/// become spaces, runs of spaces one, trimmed, at most 64 characters cut at
/// a word boundary.
fn clean(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) && !LABEL_REFUSED.contains(&c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let mut out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    while out.len() > 64 {
        match out.rfind(' ') {
            Some(at) => out.truncate(at),
            None => out.truncate(64),
        }
    }
    out
}

/// The shortest a word cut by [`shorten`] may be.
const MIN_FRAGMENT: usize = 3;

/// `text` shortened by the rule of [`shorten`]'s steps 1 to 6, `None` when
/// none fits.
fn fit(text: &str, prefix: &str, measure: &dyn Fn(&str) -> u32) -> Option<String> {
    let fits = |s: &str| label_error(s).is_none() && measure(s) <= LABEL_PIXELS;
    let mut s = clean(text);
    if s.is_empty() {
        return None;
    }
    if fits(&s) {
        return Some(s);
    }
    let p = clean(prefix);
    if !p.is_empty()
        && let Some(rest) = s.strip_prefix(&format!("{p} ")).map(str::trim)
        && !rest.is_empty()
    {
        s = rest.to_owned();
        if fits(&s) {
            return Some(s);
        }
    }
    if let Some(rest) = s.strip_prefix("The ").map(str::trim)
        && !rest.is_empty()
    {
        s = rest.to_owned();
        if fits(&s) {
            return Some(s);
        }
    }
    let mut words: Vec<String> = s
        .split(' ')
        .map(|w| {
            ABBREVIATIONS
                .iter()
                .find(|(long, _)| *long == w)
                .map_or_else(|| w.to_owned(), |(_, short)| (*short).to_owned())
        })
        .collect();
    s = words.join(" ");
    if fits(&s) {
        return Some(s);
    }
    while words.len() > 1 {
        words.pop();
        s = words.join(" ");
        if fits(&s) {
            return Some(s);
        }
    }
    // One word left: cut it, keeping at least MIN_FRAGMENT letters and no
    // punctuation at the cut.
    let word: Vec<char> = words[0].chars().collect();
    for len in (MIN_FRAGMENT..word.len()).rev() {
        let cut: String = word[..len].iter().collect();
        let cut = cut.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        if cut.chars().count() >= MIN_FRAGMENT && fits(cut) {
            return Some(cut.to_owned());
        }
    }
    None
}

/// Shorten `full` by rule until `measure` says it fits [`LABEL_PIXELS`]:
/// (1) as given (cleaned, [`clean`]); (2) without the `prefix` word(s)
/// (the hub's name); (3) without a leading "The"; (4) with
/// [`ABBREVIATIONS`]; (5) dropping the last words while two or more
/// remain; (6) cutting the one word left, never below three letters nor
/// at punctuation. When nothing fits, each of `fallbacks` in turn by the
/// same steps (a pocket's generic level word, then the map's stem in
/// title case). Never empty and never ending in a space; only when not
/// even a fallback's first three letters fit is the first fallback cut
/// further (to one character at least), which [`plan_hub`] then refuses.
pub fn shorten(
    full: &str,
    prefix: &str,
    fallbacks: &[&str],
    measure: &dyn Fn(&str) -> u32,
) -> String {
    if let Some(s) = try_shorten(full, prefix, fallbacks, measure) {
        return s;
    }
    let last = fallbacks
        .iter()
        .map(|f| clean(f))
        .chain(std::iter::once(clean(full)))
        .find(|f| !f.is_empty())
        .unwrap_or_else(|| "Area".to_owned());
    let word: String = last.split(' ').next().unwrap_or("A").to_owned();
    let mut cut = word.clone();
    while cut.chars().count() > 1 && measure(&cut) > LABEL_PIXELS {
        cut.pop();
    }
    cut
}

/// [`shorten`] without its last resort: `None` when neither `full` nor a
/// fallback fits by the steps (no cut below three letters).
pub fn try_shorten(
    full: &str,
    prefix: &str,
    fallbacks: &[&str],
    measure: &dyn Fn(&str) -> u32,
) -> Option<String> {
    fit(full, prefix, measure).or_else(|| fallbacks.iter().find_map(|f| fit(f, prefix, measure)))
}

/// The case-folded form two labels are compared in (the engine's
/// `by_lookup_name` folds case).
fn folded(label: &str) -> String {
    label.to_ascii_lowercase()
}

/// [`try_shorten`]'s label, or when it is taken (case folded) the same
/// text shortened to leave room for `" N"`, N from 2 up to 99, the first
/// free one that fits; `None` when none does.
fn unique(
    full: &str,
    prefix: &str,
    fallbacks: &[&str],
    taken: &BTreeSet<String>,
    measure: &dyn Fn(&str) -> u32,
) -> Option<String> {
    let ok = |s: &str| {
        label_error(s).is_none() && measure(s) <= LABEL_PIXELS && !taken.contains(&folded(s))
    };
    if let Some(first) = try_shorten(full, prefix, fallbacks, measure)
        && ok(&first)
    {
        return Some(first);
    }
    for n in 2..=99u32 {
        let suffix = format!(" {n}");
        let room = |s: &str| measure(&format!("{s}{suffix}"));
        if let Some(base) = try_shorten(full, prefix, fallbacks, &room) {
            let candidate = format!("{base}{suffix}");
            if ok(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn distance2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn plan2(p: [f32; 3]) -> [f64; 2] {
    [f64::from(p[0]), f64::from(p[1])]
}

/// Samples reached from the sample nearest `start` over neighbours within
/// 1.25 spacings.
fn sample_reach(samples: &[[f64; 2]], spacing: f64, start: [f64; 2]) -> Vec<bool> {
    let mut reached = vec![false; samples.len()];
    if samples.is_empty() || spacing <= 0.0 {
        return reached;
    }
    let cell = |p: [f64; 2]| {
        (
            (p[0] / spacing).floor() as i64,
            (p[1] / spacing).floor() as i64,
        )
    };
    let mut grid: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, p) in samples.iter().enumerate() {
        grid.entry(cell(*p)).or_default().push(i);
    }
    let first = (0..samples.len())
        .min_by(|a, b| {
            distance2(samples[*a], start)
                .total_cmp(&distance2(samples[*b], start))
                .then(a.cmp(b))
        })
        .expect("samples");
    let limit = (1.25 * spacing).powi(2);
    let mut queue = VecDeque::from([first]);
    reached[first] = true;
    while let Some(i) = queue.pop_front() {
        let (cx, cy) = cell(samples[i]);
        for dx in -2..=2 {
            for dy in -2..=2 {
                for &j in grid.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    if !reached[j] && distance2(samples[i], samples[j]) <= limit {
                        reached[j] = true;
                        queue.push_back(j);
                    }
                }
            }
        }
    }
    reached
}

/// Whether `stem` has the shape of a stub map's stem (`<head>_<NNN>`, a
/// head of one to four characters): the builder names stubs so, and such
/// a stem could meet one.
fn stub_shaped(stem: &str) -> bool {
    let b = stem.as_bytes();
    (5..=8).contains(&b.len())
        && b[b.len() - 4] == b'_'
        && b[b.len() - 3..].iter().all(u8::is_ascii_digit)
}

/// The suffixes a pocket stem of `level` tries, in order: the level's
/// digit, then the digit and a letter `a` to `z`.
fn suffixes(level: u8) -> Vec<String> {
    std::iter::once(level.to_string())
        .chain(('a'..='z').map(|c| format!("{level}{c}")))
        .collect()
}

/// The pocket stems of the built `levels` (lowest first) of source `stem`
/// (module notes, "Stems"), with a note for each stem that is not the
/// first choice. A candidate is taken when it is not a valid map stem (1 to
/// 8 of `a-z 0-9 _ -`), has a stub map's shape, equals (case folded) a stem
/// of `others` or an earlier pocket's, or has the head (first four
/// characters) of a stub-shaped stem of `others` while not sharing the
/// source's head (the builder would number that head's stubs from 0 and
/// could name that map again).
fn pocket_stems(
    stem: &str,
    levels: &[u8],
    others: &BTreeSet<String>,
) -> Result<Vec<(String, Option<String>)>, crate::BuildError> {
    let stem = crate::names::map_stem(stem)?;
    let others: BTreeSet<String> = others.iter().map(|o| o.to_ascii_lowercase()).collect();
    let head = |s: &str| s.chars().take(4).collect::<String>();
    let source_head = head(&stem);
    let stub_heads: BTreeSet<String> = others
        .iter()
        .filter(|o| stub_shaped(o))
        .map(|o| o[..o.len() - 4].to_owned())
        .collect();
    let mut chosen: Vec<(String, Option<String>)> = Vec::new();
    for (k, level) in levels.iter().enumerate() {
        let mut candidates: Vec<String> = Vec::new();
        if k == 0 {
            candidates.push(stem.clone());
        }
        for suffix in suffixes(*level) {
            let keep = 8usize.saturating_sub(suffix.len());
            candidates.push(format!("{}{suffix}", &stem[..stem.len().min(keep)]));
        }
        let mut refused: Vec<String> = Vec::new();
        let mut found = None;
        for c in &candidates {
            let why = if crate::names::map_stem(c).is_err() {
                Some("not a map stem")
            } else if stub_shaped(c) {
                Some("shaped like a stub map's stem")
            } else if others.contains(c) {
                Some("another map of the layer has it")
            } else if chosen.iter().any(|(s, _)| s == c) {
                Some("another pocket has it")
            } else if head(c) != source_head && stub_heads.contains(&head(c)) {
                Some("its stubs could meet another map's stem")
            } else {
                None
            };
            match why {
                Some(why) => refused.push(format!("{c} ({why})")),
                None => {
                    found = Some(c.clone());
                    break;
                }
            }
        }
        let Some(c) = found else {
            return Err(crate::BuildError::Input(format!(
                "hub of {stem}: no free stem for the pocket of level {level}; refused {}",
                refused.join(", ")
            )));
        };
        let note = (!refused.is_empty())
            .then(|| format!("stem {c} chosen; refused {}", refused.join(", ")));
        chosen.push((c, note));
    }
    Ok(chosen)
}

/// Plan a hub (module notes). `measure` gives a label's width in pixels of
/// the engine's label font.
pub fn plan_hub(
    input: &HubInput,
    measure: &dyn Fn(&str) -> u32,
) -> Result<HubPlan, crate::BuildError> {
    let error = crate::BuildError::Input;
    if input.levels.is_empty() {
        return Err(error(format!("hub {}: no level", input.name)));
    }
    crate::names::map_stem(&input.stem)?;
    let mut levels = input.levels.clone();
    levels.sort_by_key(|l| l.level);
    for pair in levels.windows(2) {
        if pair[0].level == pair[1].level {
            return Err(error(format!(
                "hub {}: level {} is given twice",
                input.name, pair[0].level
            )));
        }
    }
    // Which interior each cell belongs to.
    let mut interior_of: BTreeMap<&str, &str> = BTreeMap::new();
    for interior in &input.interiors {
        crate::names::map_stem(&interior.stem)?;
        for cell in &interior.cells {
            interior_of.insert(cell, &interior.stem);
        }
    }
    let activity = |stem: &str| {
        input
            .interiors
            .iter()
            .find(|i| i.stem == stem)
            .map_or(0, |i| i.people + i.quest)
    };
    let mut doors: Vec<HubDoor> = input.doors.clone();
    doors.sort_by(|a, b| a.reference.cmp(&b.reference));
    let fate_of = |d: &HubDoor| {
        if let Some(stem) = interior_of.get(d.target_cell.as_str()) {
            DoorFate::Interior((*stem).to_owned())
        } else if d.target_interior {
            DoorFate::Stub
        } else if input.exterior_cells.contains(&d.target_cell) {
            DoorFate::Town
        } else {
            DoorFate::Portal
        }
    };
    // Active content per level.
    let mut active: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    let mut tally = |level: u8, what: &str| {
        active.entry(level).or_default().push(what.to_owned());
    };
    for c in &input.content {
        if c.kind.active() {
            tally(c.level, c.kind.label());
        }
    }
    for d in &doors {
        match fate_of(d) {
            DoorFate::Interior(_) => tally(d.level, "door into a built interior"),
            DoorFate::Portal => tally(d.level, "way out of the hub"),
            _ => {}
        }
    }
    let mut built: Vec<&HubLevel> = Vec::new();
    let mut skipped = Vec::new();
    for level in &levels {
        let reason = if level.samples.is_empty() {
            Some("no walkable ground".to_owned())
        } else if !active.contains_key(&level.level) {
            Some(
                "no active content (no named person, quest or script object, door into a built \
                 interior or way out)"
                    .to_owned(),
            )
        } else {
            None
        };
        match reason {
            Some(reason) => skipped.push(SkippedLevel {
                level: level.level,
                reason,
            }),
            None => built.push(level),
        }
    }
    // No pocket is fine when the hub builds interiors (the town map leads
    // straight into them); with neither there is nothing to build.
    if built.is_empty() && input.interiors.is_empty() {
        return Err(error(format!(
            "hub {}: no level holds active content; nothing to build",
            input.name
        )));
    }
    let built_levels: BTreeSet<u8> = built.iter().map(|l| l.level).collect();
    // Stems (module notes, "Stems").
    let mut others: BTreeSet<String> = input.other_stems.clone();
    others.extend(input.interiors.iter().map(|i| i.stem.clone()));
    let stems: BTreeMap<u8, (String, Option<String>)> = built
        .iter()
        .map(|l| l.level)
        .zip(pocket_stems(
            &input.stem,
            &built.iter().map(|l| l.level).collect::<Vec<_>>(),
            &others,
        )?)
        .collect();
    let stem_of = |level: u8| {
        stems
            .get(&level)
            .map_or_else(|| input.stem.clone(), |(s, _)| s.clone())
    };

    // Doors.
    let door_plans: Vec<DoorPlan> = doors
        .iter()
        .map(|d| DoorPlan {
            reference: d.reference.clone(),
            level: d.level,
            fate: if built_levels.contains(&d.level) {
                fate_of(d)
            } else {
                DoorFate::LevelSkipped
            },
        })
        .collect();
    let mut portals: Vec<PortalPlan> = doors
        .iter()
        .zip(&door_plans)
        .filter(|(_, p)| p.fate == DoorFate::Portal)
        .map(|(d, _)| PortalPlan {
            reference: d.reference.clone(),
            map: stem_of(d.level),
            position: d.position,
            target_cell: d.target_cell.clone(),
        })
        .collect();

    // Exit patches.
    let mut patches = Vec::new();
    let mut dead_crossings = Vec::new();
    // Per pair of built levels, the crossings with the most contact points
    // keep exits ([`MAX_CROSSING_EXITS`]); a town-map exit at every former
    // ramp of a town of decks would catch every walk across it, and each
    // leads to the same choice.
    let mut by_pair: BTreeMap<[u8; 2], Vec<&HubCrossing>> = BTreeMap::new();
    for c in &input.crossings {
        if c.levels.iter().all(|l| built_levels.contains(l)) {
            by_pair.entry(c.levels).or_default().push(c);
        }
    }
    let mut kept: BTreeSet<&str> = BTreeSet::new();
    for list in by_pair.values_mut() {
        list.sort_by(|a, b| b.contacts.cmp(&a.contacts).then(a.label.cmp(&b.label)));
        kept.extend(
            list.iter()
                .take(MAX_CROSSING_EXITS)
                .map(|c| c.label.as_str()),
        );
    }
    for c in &input.crossings {
        let missing: Vec<u8> = c
            .levels
            .iter()
            .copied()
            .filter(|l| !built_levels.contains(l))
            .collect();
        if !missing.is_empty() {
            dead_crossings.push((
                c.label.clone(),
                format!(
                    "level {} is not built",
                    missing
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(" and ")
                ),
            ));
            continue;
        }
        if !kept.contains(c.label.as_str()) {
            let n = by_pair.get(&c.levels).map_or(0, Vec::len);
            dead_crossings.push((
                c.label.clone(),
                format!(
                    "one of {n} crossings between levels {} and {}: the {MAX_CROSSING_EXITS} \
                     with the most contact points keep exits",
                    c.levels[0], c.levels[1]
                ),
            ));
            continue;
        }
        for k in 0..2 {
            patches.push(ExitPatch {
                level: c.levels[k],
                crossing: c.label.clone(),
                point: c.points[k],
                toward: c.points[1 - k],
                other_level: c.levels[1 - k],
            });
        }
    }

    // Interiors.
    let mut interiors: Vec<InteriorPlan> = Vec::new();
    let mut taken: BTreeSet<String> = input.reserved_labels.iter().map(|l| folded(l)).collect();
    let no_label = |what: &str| {
        error(format!(
            "hub {}: no label for {what} fits {LABEL_PIXELS} pixels and is free",
            input.name
        ))
    };
    let mut sorted_interiors: Vec<&HubInterior> = input.interiors.iter().collect();
    sorted_interiors.sort_by(|a, b| a.stem.cmp(&b.stem));
    let mut interior_labels: BTreeMap<String, String> = BTreeMap::new();
    for interior in &sorted_interiors {
        let mut town_doors = Vec::new();
        let mut linked_doors = Vec::new();
        let mut inert_doors = Vec::new();
        let mut idoors = interior.doors.clone();
        idoors.sort_by(|a, b| a.reference.cmp(&b.reference));
        for d in &idoors {
            if interior_of.contains_key(d.target_cell.as_str()) {
                linked_doors.push(d.reference.clone());
            } else if d.target_interior {
                inert_doors.push(d.reference.clone());
            } else {
                // The hub's exterior, or anywhere else outside.
                town_doors.push(d.reference.clone());
                if !input.exterior_cells.contains(&d.target_cell) {
                    portals.push(PortalPlan {
                        reference: d.reference.clone(),
                        map: interior.stem.clone(),
                        position: d.position,
                        target_cell: d.target_cell.clone(),
                    });
                }
            }
        }
        // The main door: the lowest-level exterior door into it.
        let main = doors
            .iter()
            .filter(|d| fate_of(d) == DoorFate::Interior(interior.stem.clone()))
            .min_by(|a, b| {
                (!built_levels.contains(&a.level), a.level, &a.reference).cmp(&(
                    !built_levels.contains(&b.level),
                    b.level,
                    &b.reference,
                ))
            });
        let entrance_near = main
            .and_then(|m| m.partner.as_ref())
            .and_then(|p| idoors.iter().find(|d| d.reference == *p))
            .or_else(|| {
                idoors
                    .iter()
                    .find(|d| town_doors.first().is_some_and(|t| *t == d.reference))
            })
            .map(|d| [d.position[0], d.position[1]]);
        let full = interior
            .name
            .as_deref()
            .map(clean)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| title_case(&interior.stem));
        let stem_title = title_case(&interior.stem);
        let label = unique(&full, &input.name, &[&stem_title], &taken, measure)
            .ok_or_else(|| no_label(&interior.stem))?;
        taken.insert(folded(&label));
        interior_labels.insert(interior.stem.clone(), label.clone());
        interiors.push(InteriorPlan {
            stem: interior.stem.clone(),
            label,
            town_doors,
            linked_doors,
            inert_doors,
            main_door: main.map(|m| (m.reference.clone(), m.position)),
            entrance_near,
            active: interior.people + interior.quest > 0,
        });
    }
    portals.sort_by(|a, b| (&a.map, &a.reference).cmp(&(&b.map, &b.reference)));

    // Pockets, their targets and labels.
    let mut pockets = Vec::new();
    let count = built.len();
    let mut levels_into: BTreeMap<String, BTreeSet<u8>> = BTreeMap::new();
    for d in doors.iter().filter(|d| built_levels.contains(&d.level)) {
        if let DoorFate::Interior(stem) = fate_of(d) {
            levels_into.entry(stem).or_default().insert(d.level);
        }
    }
    for (rank, level) in built.iter().enumerate() {
        let l = level.level;
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &level.samples {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let focus = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let on_level_doors: Vec<(&HubDoor, DoorFate)> = doors
            .iter()
            .filter(|d| d.level == l)
            .map(|d| (d, fate_of(d)))
            .collect();
        let best_interior = on_level_doors
            .iter()
            .filter_map(|(d, f)| match f {
                DoorFate::Interior(stem) => Some((*d, stem.clone())),
                _ => None,
            })
            .max_by(|a, b| {
                activity(&a.1)
                    .cmp(&activity(&b.1))
                    .then(b.0.reference.cmp(&a.0.reference))
            });
        // The label names an interior only this pocket leads into: one
        // entered from two pockets tells them apart by nothing.
        let own_interior = on_level_doors
            .iter()
            .filter_map(|(d, f)| match f {
                DoorFate::Interior(stem)
                    if levels_into
                        .get(stem)
                        .is_some_and(|ls| ls.len() == 1 && ls.contains(&l)) =>
                {
                    Some((*d, stem.clone()))
                }
                _ => None,
            })
            .max_by(|a, b| {
                activity(&a.1)
                    .cmp(&activity(&b.1))
                    .then(b.0.reference.cmp(&a.0.reference))
            });
        let mut content: Vec<&HubContent> = input.content.iter().filter(|c| c.level == l).collect();
        content.sort_by(|a, b| a.reference.cmp(&b.reference));
        let crossing = patches
            .iter()
            .filter(|p| p.level == l)
            .filter_map(|p| {
                input
                    .crossings
                    .iter()
                    .find(|c| c.label == p.crossing)
                    .map(|c| (c.contacts, p))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.crossing.cmp(&a.1.crossing)))
            .map(|(_, p)| p);
        let portal_arrival = on_level_doors.iter().any(|(_, f)| *f == DoorFate::Portal);
        let (target, from) =
            if let Some((d, _)) = on_level_doors.iter().find(|(_, f)| *f == DoorFate::Portal) {
                (plan2(d.position), format!("way out {}", d.reference))
            } else if let Some((d, stem)) = &best_interior {
                (
                    plan2(d.position),
                    format!("door {} into {stem}", d.reference),
                )
            } else if let Some(c) = content.iter().find(|c| c.kind == ContentKind::Person) {
                (plan2(c.position), format!("person {}", c.name))
            } else if let Some(c) = content.iter().find(|c| c.kind.active()) {
                (
                    plan2(c.position),
                    format!("{} {}", c.kind.label(), c.reference),
                )
            } else if let Some(p) = crossing {
                (plan2(p.point), format!("crossing {}", p.crossing))
            } else {
                (focus, "focus".to_owned())
            };
        let generic = generic_term(rank, count);
        let landmark = input
            .landmarks
            .iter()
            .filter(|m| m.level == l && !clean(&m.name).is_empty())
            .max_by(|a, b| {
                a.weight
                    .total_cmp(&b.weight)
                    .then(b.reference.cmp(&a.reference))
            });
        let full = match (landmark, &own_interior) {
            // Arriving through the way into the hub: its entrance, as the
            // retail town maps name theirs.
            _ if portal_arrival => format!("{} Entrance", input.name),
            (Some(m), _) => format!("{} {}", input.name, clean(&m.name)),
            (None, Some((_, stem))) => format!(
                "{} {generic} by {}",
                input.name,
                interior_labels.get(stem).cloned().unwrap_or_default()
            ),
            (None, None) => format!("{} {generic}", input.name),
        };
        let plain = format!("{} {generic}", input.name);
        let stem_title = title_case(&stem_of(l));
        let fallbacks = [generic, stem_title.as_str()];
        // The feature's label when it is free, else the plain one, else
        // numbered.
        // A feature's label only whole: dropping the hub's name is fine,
        // an abbreviated or cut word reads worse than the plain label.
        let whole: BTreeSet<&str> = full.split_whitespace().collect();
        let first = try_shorten(&full, &input.name, &fallbacks, measure)
            .filter(|f| f.split_whitespace().all(|w| whole.contains(w)));
        let label = if let Some(first) = first.filter(|f| {
            label_error(f).is_none() && measure(f) <= LABEL_PIXELS && !taken.contains(&folded(f))
        }) {
            first
        } else {
            unique(&plain, &input.name, &fallbacks, &taken, measure)
                .ok_or_else(|| no_label(&stem_of(l)))?
        };
        taken.insert(folded(&label));
        let mut why: BTreeMap<String, usize> = BTreeMap::new();
        for w in active.get(&l).into_iter().flatten() {
            *why.entry(w.clone()).or_insert(0) += 1;
        }
        pockets.push(PocketPlan {
            level: l,
            stem: stem_of(l),
            label,
            focus,
            height: level.height,
            samples: level.samples.len(),
            active: why.into_iter().map(|(w, n)| format!("{n} {w}")).collect(),
            entrance_target: target,
            entrance_from: from,
            stem_note: stems.get(&l).and_then(|(_, n)| n.clone()),
        });
    }

    // Entrances: pockets, active interiors, the rest.
    let mut all: Vec<EntrancePlan> = pockets
        .iter()
        .map(|p| EntrancePlan {
            stem: p.stem.clone(),
            label: p.label.clone(),
            kind: EntranceKind::Pocket(p.level),
            anchor: [
                p.entrance_target[0],
                p.entrance_target[1],
                f64::from(p.height),
            ],
        })
        .collect();
    // An interior entered only from another interior (a deck below a
    // market) has no exterior door: its marker stands at the main door of
    // the first interior with a door into it.
    // An interior entered only from other interiors takes the main door of
    // the nearest interior up the chain that has one (breadth first, by
    // the input's order): one entered through two interiors (a bar below a
    // deck below a market) still lands in the town, never at the origin.
    let door_into = |stem: &str| -> Option<[f32; 3]> {
        let mut seen: BTreeSet<&str> = BTreeSet::from([stem]);
        let mut ring: Vec<&str> = vec![stem];
        while !ring.is_empty() {
            let mut next = Vec::new();
            for &at in &ring {
                let cells: BTreeSet<&str> = input
                    .interiors
                    .iter()
                    .filter(|i| i.stem == at)
                    .flat_map(|i| i.cells.iter().map(String::as_str))
                    .collect();
                for from in input.interiors.iter().filter(|from| {
                    from.stem != at
                        && from
                            .doors
                            .iter()
                            .any(|d| cells.contains(d.target_cell.as_str()))
                }) {
                    if let Some(p) = interiors
                        .iter()
                        .find(|i| i.stem == from.stem)
                        .and_then(|i| i.main_door.as_ref().map(|(_, p)| *p))
                    {
                        return Some(p);
                    }
                    if seen.insert(from.stem.as_str()) {
                        next.push(from.stem.as_str());
                    }
                }
            }
            ring = next;
        }
        // Through a room the layer does not build: an exterior door into
        // a cell one of the chain's doors also leads to (a stairwell
        // between the deck and a bar below it), the lowest level first,
        // then by reference.
        let built_cells: BTreeSet<&str> = input
            .interiors
            .iter()
            .flat_map(|i| i.cells.iter().map(String::as_str))
            .collect();
        let unbuilt: BTreeSet<&str> = input
            .interiors
            .iter()
            .filter(|i| seen.contains(i.stem.as_str()))
            .flat_map(|i| i.doors.iter())
            .map(|d| d.target_cell.as_str())
            .filter(|c| !built_cells.contains(c))
            .collect();
        input
            .doors
            .iter()
            .filter(|d| unbuilt.contains(d.target_cell.as_str()))
            .min_by(|a, b| (a.level, &a.reference).cmp(&(b.level, &b.reference)))
            .map(|d| d.position)
    };
    for want_active in [true, false] {
        for i in interiors.iter().filter(|i| i.active == want_active) {
            let main = i
                .main_door
                .as_ref()
                .map(|(_, p)| *p)
                .or_else(|| door_into(&i.stem));
            let anchor = main.map_or([0.0; 3], |p| {
                [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
            });
            all.push(EntrancePlan {
                stem: i.stem.clone(),
                label: i.label.clone(),
                kind: EntranceKind::Interior,
                anchor,
            });
        }
    }
    let dropped_entrances: Vec<String> = all
        .iter()
        .skip(MAX_ENTRANCES)
        .map(|e| e.stem.clone())
        .collect();
    all.truncate(MAX_ENTRANCES);

    // Ownership.
    let mut owner: BTreeMap<String, u8> = BTreeMap::new();
    for d in &doors {
        owner.insert(d.reference.clone(), d.level);
    }
    for c in &input.content {
        owner.insert(c.reference.clone(), c.level);
    }
    for m in &input.landmarks {
        owner.insert(m.reference.clone(), m.level);
    }

    // Reach on the samples.
    let mut reach: BTreeMap<u8, (Vec<bool>, &HubLevel)> = BTreeMap::new();
    for (p, level) in pockets.iter().zip(&built) {
        reach.insert(
            p.level,
            (
                sample_reach(&level.samples, input.spacing, p.entrance_target),
                level,
            ),
        );
    }
    let mut content: Vec<ContentPlan> = input
        .content
        .iter()
        .map(|c| {
            let built = built_levels.contains(&c.level);
            let reached = reach.get(&c.level).map(|(r, level)| {
                let at = plan2(c.position);
                let limit = (REACH_SPACINGS * input.spacing).powi(2);
                level
                    .samples
                    .iter()
                    .zip(r)
                    .any(|(s, hit)| *hit && distance2(*s, at) <= limit)
            });
            ContentPlan {
                reference: c.reference.clone(),
                name: c.name.clone(),
                kind: c.kind,
                level: c.level,
                pocket: built.then(|| stem_of(c.level)),
                reached,
            }
        })
        .collect();
    content.sort_by(|a, b| (a.level, &a.reference).cmp(&(b.level, &b.reference)));

    for e in &all {
        if let Some(why) = label_error(&e.label) {
            return Err(error(format!(
                "hub {}: label {:?} of {}: {why}",
                input.name, e.label, e.stem
            )));
        }
        if measure(&e.label) > LABEL_PIXELS {
            return Err(no_label(&e.stem));
        }
    }
    Ok(HubPlan {
        name: input.name.clone(),
        pockets,
        skipped,
        patches,
        dead_crossings,
        doors: door_plans,
        portals,
        interiors,
        entrances: all,
        dropped_entrances,
        content,
        owner,
        exterior_cells: input.exterior_cells.clone(),
        partners: doors
            .iter()
            .filter_map(|d| d.partner.clone().map(|p| (p, d.level)))
            .collect(),
    })
}

fn title_case(stem: &str) -> String {
    stem.split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_ascii_uppercase().to_string() + c.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl HubPlan {
    /// The pocket of `level`, if built.
    pub fn pocket(&self, level: u8) -> Option<&PocketPlan> {
        self.pockets.iter().find(|p| p.level == level)
    }

    /// Every portal reference: the wiring keeps each one's door placement
    /// (it is a placed object; module notes, (d)).
    pub fn portal_references(&self) -> BTreeSet<String> {
        self.portals.iter().map(|p| p.reference.clone()).collect()
    }

    fn content_on(&self, map: &str) -> Vec<String> {
        self.content
            .iter()
            .filter(|c| c.pocket.as_deref() == Some(map))
            .map(|c| c.reference.clone())
            .collect()
    }

    /// [`crate::BuildOptions::hub`] for the pocket of `level`.
    pub fn pocket_build(&self, level: u8) -> Option<HubMapBuild> {
        let pocket = self.pocket(level)?;
        let exclusive: BTreeSet<String> = self.owner.keys().cloned().collect();
        Some(HubMapBuild {
            hub: self.name.clone(),
            label: pocket.label.clone(),
            pocket: Some(PocketBuild {
                level,
                owner: self.owner.clone(),
                exclusive,
            }),
            town_cells: self.exterior_cells.clone(),
            town_doors: self
                .portals
                .iter()
                .filter(|p| p.map == pocket.stem)
                .map(|p| p.reference.clone())
                .collect(),
            portals: self
                .portals
                .iter()
                .filter(|p| p.map == pocket.stem)
                .map(|p| PortalPoint {
                    reference: p.reference.clone(),
                    point: p.position,
                })
                .collect(),
            patches: self
                .patches
                .iter()
                .filter(|p| p.level == level)
                .map(|p| TownPatch {
                    label: p.crossing.clone(),
                    point: p.point,
                    toward: p.toward,
                    leads_to: self
                        .pocket(p.other_level)
                        .map(|o| o.stem.clone())
                        .into_iter()
                        .collect(),
                })
                .collect(),
            door_leads: BTreeMap::new(),
            entrance_near: Some([
                pocket.entrance_target[0] as f32,
                pocket.entrance_target[1] as f32,
            ]),
            entrance_toward: Some([
                pocket.entrance_target[0] as f32,
                pocket.entrance_target[1] as f32,
            ]),
            content: self.content_on(&pocket.stem),
        })
    }

    /// [`crate::BuildOptions::hub`] for the interior `stem`.
    pub fn interior_build(&self, stem: &str) -> Option<HubMapBuild> {
        let interior = self.interiors.iter().find(|i| i.stem == stem)?;
        Some(HubMapBuild {
            hub: self.name.clone(),
            label: interior.label.clone(),
            pocket: None,
            town_cells: self.exterior_cells.clone(),
            town_doors: interior.town_doors.iter().cloned().collect(),
            portals: Vec::new(),
            patches: Vec::new(),
            door_leads: interior
                .town_doors
                .iter()
                .map(|d| {
                    let to: Vec<String> = self
                        .partners
                        .get(d)
                        .and_then(|level| self.pocket(*level))
                        .map(|p| p.stem.clone())
                        .into_iter()
                        .collect();
                    (d.clone(), to)
                })
                .collect(),
            entrance_near: interior.entrance_near,
            entrance_toward: None,
            content: Vec::new(),
        })
    }

    /// The account over the built maps (module notes, step 5): `maps` are
    /// the layer's built maps (any order; those without
    /// [`crate::BuiltMap::hub`] of this hub are ignored).
    pub fn finish(&self, maps: &[crate::BuiltMap]) -> HubReport {
        let stem_of = |file: &str| {
            file.trim_start_matches("maps/")
                .trim_end_matches(".map")
                .to_owned()
        };
        let ours: BTreeMap<String, (&crate::BuiltMap, &HubBuilt)> = maps
            .iter()
            .filter_map(|m| {
                m.hub
                    .as_ref()
                    .filter(|h| h.hub == self.name)
                    .map(|h| (stem_of(&m.file), (m, h)))
            })
            .collect();
        let mut notes = Vec::new();
        let mut entrances = Vec::new();
        for e in &self.entrances {
            let Some((map, hub)) = ours.get(&e.stem) else {
                notes.push(format!(
                    "entrance {}: map {} was not built",
                    e.label, e.stem
                ));
                continue;
            };
            let Some((elevation, hex, orientation)) = hub.entrance else {
                notes.push(format!(
                    "entrance {}: map {} has no entrance",
                    e.label, e.stem
                ));
                continue;
            };
            entrances.push(CityEntrance {
                label: e.label.clone(),
                file: map.file.clone(),
                map_number: map.number,
                elevation,
                hex,
                orientation,
                anchor: e.anchor,
            });
        }
        let exits = ours
            .iter()
            .map(|(stem, (_, h))| (stem.clone(), h.town_exits.clone()))
            .collect();
        for (stem, (_, h)) in &ours {
            for n in &h.notes {
                notes.push(format!("{stem}: {n}"));
            }
        }
        let reach = self
            .content
            .iter()
            .map(|c| {
                let built = c.pocket.as_ref().and_then(|p| ours.get(p));
                let found =
                    built.and_then(|(_, h)| h.content.iter().find(|r| r.reference == c.reference));
                let (at, reached, note) = match (&c.pocket, built, found) {
                    (None, _, _) => (None, None, "its level is not built".to_owned()),
                    (Some(p), None, _) => (None, None, format!("pocket {p} was not built")),
                    (Some(_), Some(_), Some(r)) if r.at.is_some() => (
                        r.at,
                        Some(r.reached),
                        if r.reached {
                            "reached from the pocket's entrance".to_owned()
                        } else {
                            "not reached from the pocket's entrance".to_owned()
                        },
                    ),
                    (Some(p), Some(_), _) => (None, Some(false), format!("not placed on {p}")),
                };
                ReachRow {
                    reference: c.reference.clone(),
                    name: c.name.clone(),
                    kind: c.kind,
                    level: c.level,
                    map: c.pocket.clone(),
                    at,
                    reached,
                    note,
                }
            })
            .collect();
        HubReport {
            name: self.name.clone(),
            pockets: self.pockets.clone(),
            skipped: self.skipped.clone(),
            dead_crossings: self.dead_crossings.clone(),
            doors: self.doors.clone(),
            interiors: self.interiors.clone(),
            exits,
            entrances,
            dropped_entrances: self.dropped_entrances.clone(),
            reach,
            notes,
        }
    }
}

impl HubPlan {
    /// The town-map exits of the built maps for the `sim` stage's
    /// `SimSlice::exits`, by map stem: `(door key, elevation, hex, the map
    /// it crosses to)`, one entry per grid hex and destination, the key
    /// `hub:<crossing label or door reference>` (`transpile`'s
    /// `packages::HUB_EXIT_PREFIX`). A way out of the hub leads to no map
    /// of the layer and is left out.
    pub fn sim_exits(
        &self,
        maps: &[crate::BuiltMap],
    ) -> BTreeMap<String, Vec<(String, u8, i32, String)>> {
        let mut out: BTreeMap<String, Vec<(String, u8, i32, String)>> = BTreeMap::new();
        for map in maps {
            let Some(hub) = map.hub.as_ref().filter(|h| h.hub == self.name) else {
                continue;
            };
            let stem = map
                .file
                .trim_start_matches("maps/")
                .trim_end_matches(".map")
                .to_owned();
            for exit in &hub.town_exits {
                for to in &exit.leads_to {
                    for hex in &exit.grid_hexes {
                        out.entry(stem.clone()).or_default().push((
                            format!("hub:{}", exit.from),
                            exit.elevation,
                            *hex,
                            to.clone(),
                        ));
                    }
                }
            }
        }
        out
    }
}

impl HubReport {
    /// The report as Markdown (no paths, times or hosts).
    pub fn to_markdown(&self) -> String {
        let mut out = vec![format!("## Town-map hub: {}", self.name), String::new()];
        out.push("### Pockets".into());
        out.push(String::new());
        for p in &self.pockets {
            out.push(format!(
                "- level {} -> `{}` \"{}\": {} samples, focus ({:.0}, {:.0}) at z {:.0}; built for {}; arrival sought near {}",
                p.level,
                p.stem,
                p.label,
                p.samples,
                p.focus[0],
                p.focus[1],
                p.height,
                p.active.join(", "),
                p.entrance_from
            ));
        }
        for p in &self.pockets {
            if let Some(note) = &p.stem_note {
                out.push(format!("- level {}: {note}", p.level));
            }
        }
        for s in &self.skipped {
            out.push(format!("- level {} not built: {}", s.level, s.reason));
        }
        for (label, why) in &self.dead_crossings {
            out.push(format!("- crossing {label}: no exit ({why})"));
        }
        out.push(String::new());
        out.push("### Exits (each opens the town map)".into());
        out.push(String::new());
        for (stem, exits) in &self.exits {
            for e in exits {
                out.push(format!(
                    "- `{stem}` elevation {}: {} {}{}: grids {:?}",
                    e.elevation,
                    e.kind.label(),
                    e.from,
                    e.door_hex.map_or(String::new(), |h| format!(" on hex {h}")),
                    e.grid_hexes
                ));
            }
        }
        out.push(String::new());
        out.push("### Doors of the exterior".into());
        out.push(String::new());
        for d in &self.doors {
            let fate = match &d.fate {
                DoorFate::Interior(stem) => format!("loads `{stem}`"),
                DoorFate::Stub => "stub map (interior not built)".to_owned(),
                DoorFate::Town => "opens the town map".to_owned(),
                DoorFate::Portal => "way out of the hub: opens the town map".to_owned(),
                DoorFate::LevelSkipped => "its level is not built".to_owned(),
            };
            out.push(format!("- `{}` (level {}): {fate}", d.reference, d.level));
        }
        for i in &self.interiors {
            out.push(format!(
                "- interior `{}` \"{}\": town-map doors {:?}, linked {:?}, inert {:?}",
                i.stem, i.label, i.town_doors, i.linked_doors, i.inert_doors
            ));
        }
        out.push(String::new());
        out.push("### Entrances".into());
        out.push(String::new());
        out.push("| # | Label | Map | Elevation | Hex | Facing | Anchor |".into());
        out.push("|---:|---|---|---:|---:|---:|---|".into());
        for (k, e) in self.entrances.iter().enumerate() {
            out.push(format!(
                "| {k} | {} | `{}` ({}) | {} | {} | {} | ({:.0}, {:.0}, {:.0}) |",
                e.label,
                e.file,
                e.map_number,
                e.elevation,
                e.hex,
                e.orientation,
                e.anchor[0],
                e.anchor[1],
                e.anchor[2]
            ));
        }
        for d in &self.dropped_entrances {
            out.push(format!(
                "- `{d}`: no entrance (past the engine's {MAX_ENTRANCES})"
            ));
        }
        out.push(String::new());
        out.push("### Reachability".into());
        out.push(String::new());
        out.push("| Reference | Name | Kind | Level | Map | Hex | Reached |".into());
        out.push("|---|---|---|---:|---|---:|---|".into());
        for r in &self.reach {
            out.push(format!(
                "| `{}` | {} | {} | {} | {} | {} | {} |",
                r.reference,
                if r.name.is_empty() { "-" } else { &r.name },
                r.kind.label(),
                r.level,
                r.map
                    .as_deref()
                    .map_or("-".to_owned(), |m| format!("`{m}`")),
                r.at.map_or("-".to_owned(), |(e, h)| format!("{h} (e{e})")),
                r.note
            ));
        }
        if !self.notes.is_empty() {
            out.push(String::new());
            out.push("### Notes".into());
            out.push(String::new());
            for n in &self.notes {
                out.push(format!("- {n}"));
            }
        }
        out.push(String::new());
        out.join("\n")
    }
}

/// Reach on a written elevation from `start`: walkable hexes, exit grids
/// stepped on and not walked past (as the engine's transition rule).
pub(crate) fn walk_reach(walkable: &[bool], grids: &BTreeSet<i32>, start: i32) -> Vec<bool> {
    let mut reached = vec![false; HEXES];
    if !(0..HEXES as i32).contains(&start) {
        return reached;
    }
    reached[start as usize] = true;
    let mut queue = VecDeque::from([start]);
    while let Some(at) = queue.pop_front() {
        if grids.contains(&at) && at != start {
            continue;
        }
        for n in crate::walk::neighbours(at) {
            let i = n as usize;
            if !reached[i] && (walkable[i] || grids.contains(&n)) {
                reached[i] = true;
                queue.push_back(n);
            }
        }
    }
    reached
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::fallout2::Diagnostics;
    use vault_formats::fallout2::city::CityTable;
    use vault_formats::fallout2::maps::MapsTable;

    fn measure(s: &str) -> u32 {
        7 * s.chars().count() as u32
    }

    /// A measure that fits at most `n` characters.
    fn chars(n: u32) -> impl Fn(&str) -> u32 {
        move |s: &str| s.chars().count() as u32 * LABEL_PIXELS / n
    }

    fn sound(label: &str, m: &dyn Fn(&str) -> u32) {
        assert!(label_error(label).is_none(), "{label:?}");
        assert!(m(label) <= LABEL_PIXELS, "{label:?}");
        assert!(!label.ends_with(' ') && !label.is_empty(), "{label:?}");
    }

    #[test]
    fn every_shortening_step_in_turn() {
        let full = "Megaton The Upper Apartment Building";
        // (1) as given.
        assert_eq!(shorten(full, "Megaton", &[], &chars(40)), full);
        // (2) without the hub's name.
        assert_eq!(
            shorten(full, "Megaton", &[], &chars(28)),
            "The Upper Apartment Building"
        );
        // (3) without "The".
        assert_eq!(
            shorten(full, "Megaton", &[], &chars(24)),
            "Upper Apartment Building"
        );
        // (4) abbreviated.
        assert_eq!(shorten(full, "Megaton", &[], &chars(12)), "Up Apt Bldg");
        // (5) the last words dropped.
        assert_eq!(shorten(full, "Megaton", &[], &chars(6)), "Up Apt");
        // (6) one word cut, at least three letters.
        assert_eq!(shorten("Moriarty's", "", &[], &chars(5)), "Moria");
        // Never at punctuation: "Moriarty'" is cut to "Moriarty".
        assert_eq!(shorten("Moriarty's", "", &[], &chars(9)), "Moriarty");
        // Fallbacks: the generic word, then the stem.
        assert_eq!(shorten("Xy", "", &["Ground", "Crater"], &chars(2)), "Xy");
        assert_eq!(
            shorten("Abcdefgh Ijkl", "", &["Gnd", "Crater"], &chars(3)),
            "Abc"
        );
        assert_eq!(shorten("A1", "", &["Top", "Crater"], &chars(2)), "A1");
        assert_eq!(shorten("Abcdef", "", &["Up", "Crater"], &chars(2)), "Up");
        // Nothing of three letters fits: the first fallback, cut.
        assert_eq!(shorten("Abcdef", "", &["Ground"], &chars(1)), "G");
        // Cleaned: refused characters go, spaces collapse.
        assert_eq!(
            shorten("Bad, (name)=;#  x", "", &[], &measure),
            "Bad name x"
        );
        for n in 1..=30 {
            let m = chars(n);
            let s = shorten(full, "Megaton", &["Upper", "Megaton1"], &m);
            assert!(!s.is_empty() && !s.ends_with(' '), "{n}: {s:?}");
            if n >= 3 {
                sound(&s, &m);
                // The last word is whole (a word, an abbreviation, a
                // fallback) or a cut of at least three letters.
                let last = s.rsplit(' ').next().unwrap();
                let whole = full.split(' ').any(|w| w == last)
                    || ABBREVIATIONS.iter().any(|(_, a)| *a == last)
                    || ["Upper", "Megaton1"].contains(&last);
                assert!(whole || last.len() >= MIN_FRAGMENT, "{n}: {s:?}");
            }
        }
    }

    #[test]
    fn unique_numbers_a_taken_label_within_the_measure() {
        let taken = BTreeSet::from(["clinic".to_owned()]);
        assert_eq!(
            unique("Clinic", "", &[], &taken, &measure).unwrap(),
            "Clinic 2"
        );
        // Case folded, and with room made for the number.
        let taken = BTreeSet::from(["abcdef".to_owned(), "abcd 2".to_owned()]);
        let m = chars(6);
        let got = unique("ABCDEF", "", &["Upper"], &taken, &m).unwrap();
        assert_eq!(got, "ABCD 3");
        sound(&got, &m);
        // No room at all for a number: none.
        let taken = BTreeSet::from(["abc".to_owned()]);
        assert!(unique("Abc", "", &[], &taken, &chars(3)).is_none());
    }

    #[test]
    fn pocket_stems_by_rule() {
        let none = BTreeSet::new();
        let stems =
            |stem: &str, others: &BTreeSet<String>| pocket_stems(stem, &[0, 1, 2], others).unwrap();
        let plain = |v: Vec<(String, Option<String>)>| -> Vec<String> {
            v.into_iter().map(|(s, _)| s).collect()
        };
        assert_eq!(plain(stems("rc", &none)), ["rc", "rc1", "rc2"]);
        assert_eq!(
            plain(stems("megaton", &none)),
            ["megaton", "megaton1", "megaton2"]
        );
        assert_eq!(
            plain(stems("megatonx", &none)),
            ["megatonx", "megaton1", "megaton2"]
        );
        // Taken by another map: the next suffix, noted.
        let others = BTreeSet::from(["megaton1".to_owned(), "RC1".to_owned()]);
        let got = stems("megaton", &others);
        assert_eq!(got[1].0, "megato1a");
        assert!(
            got[1]
                .1
                .as_deref()
                .unwrap()
                .contains("megaton1 (another map")
        );
        assert_eq!(plain(stems("rc", &others))[1], "rc1a");
        // The source's own stem taken: the lowest pocket takes a suffix too.
        let others = BTreeSet::from(["rc".to_owned()]);
        assert_eq!(plain(stems("rc", &others)), ["rc0", "rc1", "rc2"]);
        // A stub-shaped candidate, or the head of another map's stub, is
        // skipped.
        assert!(stub_shaped("mega_001") && !stub_shaped("megaton1"));
        let others = BTreeSet::from(["ab1_000".to_owned()]);
        let got = stems("ab", &others);
        assert_eq!(got[1].0, "ab1a");
        assert!(got[1].1.as_deref().unwrap().contains("stubs"));
        // A bad source stem is refused.
        assert!(pocket_stems("toolongstem", &[0], &none).is_err());
    }

    #[test]
    fn labels_round_trip_through_the_engine_tables() {
        let label = "Moriarty's Bar 2";
        assert!(label_error(label).is_none());
        let maps = format!(
            "[Map 000]\nmap_name=crater\nlookup_name={label}\nrandom_start_point_0=elev:0, tile_num:20100\n"
        );
        let mut notes = Diagnostics::default();
        let table = MapsTable::parse(maps.as_bytes(), &mut notes).unwrap();
        assert!(notes.0.is_empty(), "{:?}", notes.0);
        assert_eq!(table.get(0).unwrap().lookup_name.as_deref(), Some(label));
        let city = |name: &str| {
            format!(
                "[Area 00]\narea_name=Crater\nworld_pos=100,100\nstart_state=On\nsize=Medium\n\
                 townmap_art_idx=-1\ntownmap_label_art_idx=-1\nentrance_0=On,10,20,{name},0,20100,2\n"
            )
        };
        let entrance = |name: &str| {
            let mut notes = Diagnostics::default();
            let parsed =
                CityTable::parse(city(name).as_bytes(), &table, [1400, 1500], &mut notes).unwrap();
            parsed
                .get(0)
                .and_then(|a| a.entrances.first().cloned().flatten())
        };
        let e = entrance(label).expect("the entrance is valid");
        assert_eq!(e.map, 0);
        // Case folded, as the engine matches.
        assert!(entrance("moriarty's bar 2").is_some());
        // What label_error refuses breaks the entrance or the record.
        assert!(entrance("Moriarty's, Bar 2").is_none());
        assert!(label_error("Moriarty's, Bar 2").is_some());
        assert!(label_error(" Bar").is_some() && label_error("Bar ").is_some());
        for c in LABEL_REFUSED {
            assert!(label_error(&format!("A{c}B")).is_some());
        }
        let mut notes = Diagnostics::default();
        let bad =
            MapsTable::parse(b"[Map 000]\nmap_name=crater\nlookup_name=A=B\n", &mut notes).unwrap();
        assert!(bad.get(0).unwrap().lookup_name.is_none());
        // A comment marker cuts the value.
        let mut notes = Diagnostics::default();
        let cut = MapsTable::parse(
            b"[Map 000]\nmap_name=crater\nlookup_name=Bar; x\n",
            &mut notes,
        )
        .unwrap();
        assert_eq!(cut.get(0).unwrap().lookup_name.as_deref(), Some("Bar"));
    }

    #[test]
    fn sample_reach_follows_neighbours() {
        let samples = vec![[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [100.0, 0.0]];
        let r = sample_reach(&samples, 10.0, [0.0, 0.0]);
        assert_eq!(r, vec![true, true, true, false]);
    }
}
