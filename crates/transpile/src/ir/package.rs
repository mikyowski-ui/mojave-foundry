//! AI packages (contracts 11.1, spec 3.7).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::expr::Cond;
use super::id::{FormKey, SimId};

/// An AI package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    /// [`super::SimKind::Package`].
    pub id: SimId,
    /// Editor id, as stored.
    pub editor_id: String,
    /// The type.
    pub kind: PackageKind,
    /// `PKDT` general flags.
    pub flags: u32,
    /// `PKDT` behaviour flags (0 until the extraction decodes them).
    pub behaviour_flags: u16,
    /// `PKDT` type-specific flags (0 until the extraction decodes them).
    pub type_flags: u16,
    /// Where.
    pub location: Option<Location>,
    /// Whom or what.
    pub target: Option<Target>,
    /// When.
    pub schedule: Schedule,
    /// Conditions.
    pub condition: Cond,
    /// Begin, end and change scripts.
    pub events: Vec<(PackageEvent, Option<SimId>)>,
    /// The behaviour that runs it (spec 7.3).
    pub runner: Runner,
    /// A dialogue package's topic ([`super::SimKind::Topic`]), when the
    /// slice has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<SimId>,
    /// A patrol's points that carry data, by reference: those on the chains
    /// of linked references from its starts (`crate::packages`, "Patrols").
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<FormKey, PatrolPoint>,
    /// A patrol that does not start over at the end of its chain
    /// (`fnv_esm::Package::patrol_repeats` false).
    #[serde(default, skip_serializing_if = "is_false")]
    pub patrol_once: bool,
}

/// What an actor walking a patrol does at one of its points (`XPRD` and
/// what follows it on the placed reference).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PatrolPoint {
    /// How long it waits there, game ticks (a tenth of a second each).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub idle: u32,
    /// What it runs on arrival, itself the running reference
    /// ([`super::script_sub::PATROL_POINT`]): the point's script, then a
    /// block that says its topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<SimId>,
}

impl PatrolPoint {
    /// Whether nothing happens there: the actor walks on.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What a patrol does after its last point on a map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatrolEnd {
    /// It goes on to [`Place::patrol_loop`].
    #[default]
    Loop,
    /// The actor stands there until its package changes.
    Stand,
    /// The package completes there and the actor stands.
    Complete,
}

/// A package type; the stored numbers are in [`PackageKind::from_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    /// 0
    Find,
    /// 1
    Follow,
    /// 2
    Escort,
    /// 3
    Eat,
    /// 4
    Sleep,
    /// 5
    Wander,
    /// 6
    Travel,
    /// 7
    Accompany,
    /// 8
    UseItemAt,
    /// 9
    Ambush,
    /// 10
    FleeNotCombat,
    /// 12
    Sandbox,
    /// 13
    Patrol,
    /// 14
    Guard,
    /// 15
    Dialogue,
    /// 16
    UseWeapon,
    /// Any other stored number.
    Other(u8),
}

impl PackageKind {
    /// The kind of a stored type number.
    pub fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Find,
            1 => Self::Follow,
            2 => Self::Escort,
            3 => Self::Eat,
            4 => Self::Sleep,
            5 => Self::Wander,
            6 => Self::Travel,
            7 => Self::Accompany,
            8 => Self::UseItemAt,
            9 => Self::Ambush,
            10 => Self::FleeNotCombat,
            12 => Self::Sandbox,
            13 => Self::Patrol,
            14 => Self::Guard,
            15 => Self::Dialogue,
            16 => Self::UseWeapon,
            other => Self::Other(other),
        }
    }

    /// The runner of spec 7.3's table. Types the table does not name wait.
    pub fn runner(self) -> Runner {
        match self {
            Self::Travel
            | Self::Eat
            | Self::Sleep
            | Self::UseItemAt
            | Self::Find
            | Self::Patrol
            | Self::Ambush => Runner::Travel,
            Self::Sandbox | Self::Wander => Runner::Sandbox,
            Self::Follow | Self::Escort | Self::Accompany => Runner::Follow,
            Self::Guard => Runner::Guard,
            Self::Dialogue => Runner::Wait,
            Self::FleeNotCombat | Self::UseWeapon | Self::Other(_) => Runner::None,
        }
    }
}

/// A package location (`PLDT`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// 0: near a reference.
    NearRef {
        /// The reference.
        r: FormKey,
        /// Radius, game units.
        radius: i32,
    },
    /// 1: in a cell.
    InCell {
        /// The cell.
        cell: FormKey,
        /// Radius, game units.
        radius: i32,
    },
    /// 2: near the current location.
    NearCurrent {
        /// Radius, game units.
        radius: i32,
    },
    /// 3: near the editor location.
    NearEditor {
        /// Radius, game units.
        radius: i32,
    },
    /// 4: an object.
    ObjectId(FormKey),
    /// 5: an object type.
    ObjectType(u32),
    /// 6: near the linked reference.
    NearLinkedRef {
        /// Radius, game units.
        radius: i32,
    },
    /// 7: at the package location.
    AtPackageLocation,
}

/// A package target (`PTDT`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// 0: a specific reference.
    Ref(FormKey),
    /// 1: an object id.
    Object(FormKey),
    /// 2: an object type.
    ObjectType(u32),
    /// 3: the linked reference.
    LinkedRef,
}

/// When a package runs; -1 is "any".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Month, or -1.
    pub month: i8,
    /// Day of the week, or -1.
    pub day_of_week: i8,
    /// Date (0 any).
    pub date: u8,
    /// Hour, or -1.
    pub hour: i8,
    /// Duration in hours.
    pub duration_hours: i32,
}

impl Schedule {
    /// Any time.
    pub const ANY: Schedule = Schedule {
        month: -1,
        day_of_week: -1,
        date: 0,
        hour: -1,
        duration_hours: 0,
    };
}

/// A package event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageEvent {
    /// `POBA`
    Begin,
    /// `POEA`
    End,
    /// `POCA`
    Change,
}

/// The behaviour that runs a package (spec 7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runner {
    /// Walk to a location, then stand.
    Travel,
    /// Walk among candidate hexes.
    Sandbox,
    /// Keep near a target.
    Follow,
    /// Stand facing a direction.
    Guard,
    /// Stand where it is.
    Wait,
    /// Not run.
    None,
    /// A dialogue package with another actor (`crate::conversation`): walk
    /// to the target, then say the conversation's lines in turn.
    Converse,
    /// A dialogue package with the player (`crate::conversation`): walk to
    /// the player, then open the dialogue once.
    Greet,
}

/// How one actor base runs its packages (spec 7): the runner's input in
/// the critter program. Built by [`crate::packages`]; `Module::runs` is
/// keyed by the base.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorRun {
    /// The actor base.
    pub base: FormKey,
    /// Its package slots, in `PKID` order (spec 7.2 walks them in order).
    pub slots: Vec<RunSlot>,
    /// Combat hand-off and team (spec 7.5).
    pub combat: Combat,
    /// The factions of the base, in order, after templates: the indices
    /// of the faction-override globals ([`super::actor_sub::FACTION`]).
    pub factions: Vec<FormKey>,
    /// Presence copies (spec 7.6, owner decision 5): the maps holding a
    /// copy of the actor, sorted, its own map included; empty when the
    /// actor is not copied.
    pub presence: Vec<String>,
    /// With copies: where the actor is when no slot is selected (home, its
    /// copies hidden), one row per map of `presence` (spec 7.6). Empty when
    /// the actor is not copied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle: Vec<SlotPresence>,
}

/// One package slot of an actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunSlot {
    /// The package ([`super::SimKind::Package`]).
    pub package: SimId,
    /// The behaviour; [`Runner::Wait`] for a counted fallback.
    pub runner: Runner,
    /// The source type.
    pub kind: PackageKind,
    /// Run rather than walk (general flag "always run").
    pub run: bool,
    /// The condition, folded for this actor as the subject (spec 4.2).
    pub condition: Cond,
    /// When it applies.
    pub schedule: Schedule,
    /// Where, per map the actor stands on.
    pub places: Vec<Place>,
    /// Whom it follows or faces.
    pub target: Option<RunTarget>,
    /// Why the slot is a fallback (the actor stands), when it is one.
    pub fallback: Option<String>,
    /// A script package (`AddScriptPackage`) that is not in the actor's
    /// own package list: selected only while a script holds it, never by
    /// the schedule walk (`crate::package_bus`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub script_only: bool,
    /// General flag "once per day": once the package completes, the
    /// selection walk skips the slot until the next game day
    /// ([`crate::packages::ONCE_PER_DAY`]).
    #[serde(default, skip_serializing_if = "is_false")]
    pub once_a_day: bool,
    /// Where an actor with presence copies (spec 7.6) is while this slot
    /// runs: one row per map of [`ActorRun::presence`], in its order.
    /// Empty for an actor with no copies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presence: Vec<SlotPresence>,
}

/// One map's row of a slot's presence (spec 7.6, `crate::packages` notes,
/// "Presence"): whether the slot puts the actor on the map, and the hexes
/// its instance there appears on or leaves by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotPresence {
    /// The map's stem.
    pub map: String,
    /// The slot puts the actor here: its instance on this map shows itself.
    pub here: bool,
    /// Here: the hex an instance not yet shown moves to at map entry (the
    /// place's first sandbox candidate, its fixed hex or first patrol
    /// point, else where the instance was placed). `None`: it stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter: Option<HexAt>,
    /// Here, on another map than the actor's home: the door hex it appears
    /// on while the player watches (the first door on the shortest door
    /// path from this map toward home: the way it came). `None`: `enter`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrive: Option<HexAt>,
    /// Not here: the first door on the shortest door path from this map to
    /// the nearest map where the slot puts the actor (home when it puts it
    /// nowhere). A shown instance walks there while the player watches,
    /// then hides; `None`: it hides at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<HexAt>,
    /// The slot names no place of its own: the actor stays on the map the
    /// player last saw it on (`actor_state::SEEN_AV`), and `here` holds
    /// only until it was seen once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stays: bool,
}

/// A package location resolved on one map (spec 7.3, "Locations to
/// hexes").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The map's stem.
    pub map: String,
    /// What the location is anchored on.
    pub anchor: Anchor,
    /// The radius in hexes: `ceil(radius / 70)`.
    pub radius: u32,
    /// Sandbox candidates: up to 16 walkable hexes within the radius in
    /// the anchor's component, sampled deterministically (sorted by
    /// distance to the anchor, then hex, every k-th). Empty when the slot
    /// is not a sandbox or no walkable data was given.
    pub candidates: Vec<HexAt>,
    /// A patrol's points on this map (spec 7.3, "Patrol cycles the linked
    /// references' hexes"): the chain of linked references from the
    /// package's start, in chain order, each once, on the elevation of
    /// the first. Empty unless the slot is a patrol with at least two
    /// points here, or one that runs a script.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patrol: Vec<HexAt>,
    /// The point a patrol goes on to after its last: where its chain loops
    /// back (0 for a chain that ends, which restarts from its first point).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub patrol_loop: u32,
    /// What the actor does at each point of `patrol`, in its order; empty
    /// when no point here carries data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patrol_points: Vec<PatrolPoint>,
    /// What follows the last point.
    #[serde(default, skip_serializing_if = "is_loop")]
    pub patrol_end: PatrolEnd,
    /// A town-map hub's exit on the actor's home map (`packages` notes,
    /// "Hubs"): the map it leads to. The actor walks to the anchor (the
    /// exit) and, there, hides until the slot ends; it then shows again
    /// on the exit and resumes. `None` for every other place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_to: Option<String>,
    /// A place on another map of the hub than the actor's home: a presence
    /// copy here shows itself on this hex (the exit that leads back home)
    /// when the slot starts here, and hides when the slot ends. `None` for
    /// every other place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrive: Option<HexAt>,
}

fn is_loop(value: &PatrolEnd) -> bool {
    *value == PatrolEnd::Loop
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A hex at an elevation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HexAt {
    /// Elevation 0 to 2.
    pub elevation: u8,
    /// Hex 0 to 39,999.
    pub hex: u32,
}

/// What a location is anchored on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// A placed reference on the same map: its hex (static) or its
    /// current tile (a critter).
    Ref(FormKey),
    /// A known hex (a reference placed on the map, a linked reference).
    Hex(HexAt),
    /// The actor's own placed hex (`L_ANCHOR`, set on first run).
    Editor,
    /// Where the actor stands when the package is selected.
    Current,
    /// The player, wherever it stands (a location near the player's
    /// reference): the actor walks until it is within the place's radius.
    Player,
}

/// Whom a package follows or faces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTarget {
    /// The player.
    Player,
    /// A placed reference.
    Ref(FormKey),
}

/// How an actor fights (spec 7.5, owner decision 11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combat {
    /// Hostile to the player: attacks on sight with the hostile packet.
    pub hostile: bool,
    /// Why, in words, for the report.
    pub reason: String,
    /// The faction whose members form the actor's team (its first
    /// non-crime faction); the lowering numbers teams from 100 in
    /// `Module::teams` order. `None`: no faction, own team.
    pub team: Option<FormKey>,
    /// Aggression (`AIDT`) after templates.
    pub aggression: u8,
    /// Confidence after templates.
    pub confidence: u8,
    /// Assistance after templates.
    pub assistance: u8,
}

/// A scripted conversation of an actor (`crate::conversation`): a
/// dialogue package's, or one a script starts with `StartConversation`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    /// The dialogue package ([`super::SimKind::Package`]), or for a
    /// script's request the speaker base under [`super::SimKind::Package`]
    /// with sub `crate::conversation::REQUEST_SUB + n`.
    pub id: SimId,
    /// The speaker's base.
    pub speaker: FormKey,
    /// Whom it talks to: the player (a force-greet) or a placed actor.
    pub target: RunTarget,
    /// The topic the conversation opens on, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<SimId>,
    /// With another actor: the beats, the first opening it. Empty with the
    /// player.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beats: Vec<Beat>,
    /// A script's request (`StartConversation`), not a package.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_script: bool,
}

/// One turn of a conversation: the lines one party may say, in order; the
/// first whose condition passes is said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Beat {
    /// Who says it: 0 the speaker, 1 the target.
    pub side: u8,
    /// The candidate lines.
    pub lines: Vec<BeatLine>,
}

/// A candidate line of a [`Beat`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeatLine {
    /// The INFO ([`super::SimKind::Info`]).
    pub info: SimId,
    /// Its condition, for the side that says it, as the speaker's program
    /// reads it (the target is its placed reference).
    pub cond: Cond,
    /// The beat said next (by the other party), `None` when the
    /// conversation ends with this line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u32>,
}
