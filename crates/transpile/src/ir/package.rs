//! AI packages (contracts 11.1, spec 3.7).

use std::collections::{BTreeMap, BTreeSet};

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
    /// How far from the target, in the source's units (0: not said).
    #[serde(default, skip_serializing_if = "not_said")]
    pub target_distance: i32,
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
    /// How it uses its weapon ([`PackageKind::UseWeapon`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shooting: Option<Shooting>,
    /// A patrol's points that carry data, by reference: those on the chains
    /// of linked references from its starts (`crate::packages`, "Patrols").
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<FormKey, PatrolPoint>,
    /// A patrol that does not start over at the end of its chain
    /// (`fnv_esm::Package::patrol_repeats` false).
    #[serde(default, skip_serializing_if = "is_false")]
    pub patrol_once: bool,
}

/// How a package uses its weapon (`PKW3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shooting {
    /// At whom or what.
    pub target: Target,
    /// It hurts nobody ("do no damage").
    pub harmless: bool,
    /// Every shot hits.
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_hits: bool,
    /// It waits while something is between ("hold fire when blocked").
    #[serde(default, skip_serializing_if = "is_false")]
    pub holds_fire: bool,
    /// How many bursts; `None`: it repeats.
    pub bursts: Option<u16>,
    /// Shots in a burst, least and most.
    pub shots: (u16, u16),
    /// Game ticks between bursts, least and most.
    pub pause: (u32, u32),
}

/// Where a shooter aims, and what a shot does ([`RunSlot::aim`],
/// [`ScriptedShot`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aim {
    /// Where the target stands, per map; empty for a person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spots: Vec<(String, HexAt)>,
    /// The person aimed at, who may walk about (a harmless shot, or one
    /// that [`Aim::strikes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<RunTarget>,
    /// The attack animation of the shooter.
    pub animation: u8,
    /// Attack animations in a burst, least and most: one for an automatic
    /// weapon, whose animation is the burst.
    pub volley: (u16, u16),
    /// Bursts; `None`: it repeats.
    pub bursts: Option<u16>,
    /// Game ticks between bursts, least and most.
    pub pause: (u32, u32),
    /// The thing it breaks ([`crate::destruction`]) and the damage of one
    /// animation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breaks: Option<(FormKey, i32)>,
    /// The person aimed at has an `OnHit` block for this shooter, which a
    /// shot runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikes: Option<Strike>,
}

/// A shot that runs the `OnHit` blocks of the person it is meant for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strike {
    /// The shooter's reference: who hits, for the block.
    pub by: FormKey,
    /// Not made while the shooter does not see the target.
    pub holds_fire: bool,
}

/// A shot a script asks for (`X.UseWeapon weapon from target ...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptedShot {
    /// Who shoots.
    pub shooter: FormKey,
    /// The weapon.
    pub weapon: Option<FormKey>,
    /// At what.
    pub target: FormKey,
    /// "Do no damage".
    pub harmless: bool,
    /// The aim; its `bursts` are the call's.
    pub aim: Aim,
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
            Self::UseWeapon => Runner::Shoot,
            Self::FleeNotCombat | Self::Other(_) => Runner::None,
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

/// A door a person's packages lock and unlock ([`crate::door_hours`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoorHours {
    /// The placed person.
    pub who: FormKey,
    /// The side of the door that keeps the lock state.
    pub door: FormKey,
    /// The global of the last look: the hour, the shift that held then, and
    /// what is still to come.
    pub state: SimId,
    /// Holds while the person does anything at all.
    pub awake: Cond,
    /// The day, in the order the packages are asked.
    pub shifts: Vec<Shift>,
}

/// One package of such a person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shift {
    /// When it applies.
    pub schedule: Schedule,
    /// Its condition, the person named by reference.
    pub condition: Cond,
    /// What it does to the door.
    pub events: LockEvents,
    /// Where it leads, per map.
    pub places: Vec<ShiftPlace>,
}

/// What a package does to its doors: `true` locks, `false` unlocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEvents {
    /// Where it begins.
    pub begins: Option<bool>,
    /// Where it ends.
    pub ends: Option<bool>,
    /// When its place is reached.
    pub there: Option<bool>,
}

/// Where a package leads on one map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShiftPlace {
    /// The map's stem.
    pub map: String,
    /// The hex.
    pub at: HexAt,
    /// How near counts as there.
    pub radius: u32,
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
    /// Walk to a location, then shoot at a thing ([`RunSlot::aim`],
    /// `crate::shooting`).
    Shoot,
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
    /// With several placed references (contracts 14.30): the presence of
    /// each reference that has copies, sorted by reference; `presence`,
    /// `idle` and the slots' rows above are then empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ReferencePresence>,
    /// Somebody only scripts make (contracts 14.163): the maps and the
    /// elevations it is made on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub made_on: BTreeSet<(String, u8)>,
    /// Points for the ways of this actor the engine's route search does not
    /// manage (contracts 14.104, [`crate::long_ways`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<LongWay>,
    /// He stands on ground wide enough for such ways: when no route is
    /// found and no point serves, he goes some way in the goal's direction.
    #[serde(default, skip_serializing_if = "is_false")]
    pub far: bool,
}

/// The points of the ways to one goal ([`ActorRun::ways`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongWay {
    /// The map's stem.
    pub map: String,
    /// The elevation.
    pub elevation: u8,
    /// The goal's hex.
    pub goal: u32,
    /// It serves walks to hexes this near to the goal too.
    pub reach: u32,
    /// The hexes to stop at, the nearest to the goal (on foot) first.
    pub points: Vec<u32>,
}

impl ActorRun {
    /// How many presence rows' maps the actor has: its own, or those of
    /// its references with copies.
    pub fn presence_maps(&self) -> usize {
        self.presence.len()
            + self
                .references
                .iter()
                .map(|r| r.presence.len())
                .sum::<usize>()
    }
}

/// The presence of one placed reference with copies, of an actor base with
/// several (contracts 14.30): the other references of the base stand where
/// they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferencePresence {
    /// The placed reference.
    pub reference: FormKey,
    /// The maps it stands on, its copies' and its own, sorted.
    pub presence: Vec<String>,
    /// As [`ActorRun::idle`], for this reference.
    pub idle: Vec<SlotPresence>,
    /// Per slot of the run, as [`RunSlot::presence`], for this reference.
    pub slots: Vec<Vec<SlotPresence>>,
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
    /// A [`Runner::Follow`] that guards its target (contracts 14.116): how
    /// far away it may stay, in the source's units (0: not said).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guards: Option<i32>,
    /// What it shoots at ([`Runner::Shoot`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<Aim>,
    /// Why the slot is a fallback (the actor stands), when it is one.
    pub fallback: Option<String>,
    /// A script package (`AddScriptPackage`) that is not in the actor's
    /// own package list: selected only while a script holds it, never by
    /// the schedule walk (`crate::package_bus`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub script_only: bool,
    /// Some script gives it, and it has an end: when it completes it is let
    /// go, and the actor goes on with his own list (contracts 14.81).
    #[serde(default, skip_serializing_if = "is_false")]
    pub let_go: bool,
    /// The hours he stays at his journey's end before he is let go: the
    /// package's duration (contracts 14.220).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stays: Option<i32>,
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
    /// Of an actor with several placed references, those the slot sends
    /// elsewhere than `places` or `target` say, grouped by where: one with
    /// a linked reference of its own, or one that stands elsewhere and
    /// stays near there (contracts 14.50).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own: Vec<OwnPlaces>,
    /// A scripted patrol whose points lie on several maps, leg by leg
    /// (contracts 14.69). Empty for every other slot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub legs: Vec<Leg>,
    /// The leg that follows the last one; `None`: the patrol ends there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legs_loop: Option<u32>,
    /// Which references of the actor walk the legs; empty: its only one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leg_walkers: Vec<FormKey>,
    /// A round from town to town by the clock (contracts 14.182).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<Round>,
}

/// A ring of posts, each on a map of its own ([`RunSlot::round`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Round {
    /// When the share of each post is over, in game ticks from the beginning
    /// of the round; the last one is the length of the round.
    pub until: Vec<u32>,
    /// Who goes it.
    pub walkers: Vec<RoundWalker>,
}

/// One person of a [`Round`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundWalker {
    /// The placed reference.
    pub reference: FormKey,
    /// How far into the round they are when time begins.
    pub from: u32,
    /// Their place at each post: the map's stem, and where they stand.
    pub posts: Vec<(String, HexAt)>,
    /// The PIDs of the goods they trade with, one stock for every post.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goods: Vec<u32>,
}

/// A stretch of a patrol on one storey of one map ([`RunSlot::legs`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leg {
    /// The map's stem.
    pub map: String,
    /// The points, in chain order.
    pub points: Vec<HexAt>,
    /// What the actor does at each point.
    pub data: Vec<PatrolPoint>,
    /// From each point to the end of the leg on foot, waits included, in
    /// game ticks: how long the leg takes when the player is not there.
    pub rest: Vec<u32>,
    /// A script here says something, gives out a package or does what the
    /// player should see: the leg waits until he is on its map.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waits: bool,
    /// A way leads from here to the map the patrol begins on: whoever is
    /// here when it begins goes there first.
    #[serde(default, skip_serializing_if = "is_false")]
    pub back: bool,
}

/// Where a slot sends some references of its actor ([`RunSlot::own`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnPlaces {
    /// The placed references.
    pub references: Vec<FormKey>,
    /// As [`RunSlot::places`], on the maps these references stand on. Empty
    /// when the slot has nowhere to send them: they stand.
    pub places: Vec<Place>,
    /// As [`RunSlot::target`], for a follow. `None`: they stand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<RunTarget>,
}

impl RunSlot {
    /// Every place of the slot, those of its actor's single references
    /// included.
    pub fn all_places(&self) -> impl Iterator<Item = &Place> {
        self.places
            .iter()
            .chain(self.own.iter().flat_map(|o| o.places.iter()))
    }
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
    /// The slot follows someone who is on several maps in turn: the actor
    /// is here only while that one is. `here` then says whether that one
    /// can be on this map at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<Company>,
    /// The slot has a place elsewhere, and a way leads there from this map:
    /// once it is selected it ends a presence move that put the actor on
    /// this map (`crate::package_bus::presence_global`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub leaves: bool,
    /// Not here, for the package a script gives: whoever leaves by `door`
    /// is expected on the next map (contracts 14.221).
    #[serde(default, skip_serializing_if = "is_false")]
    pub sent: bool,
    /// Here, for the package a script gives: where they come in from the
    /// maps next door, while they are still on the way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways_in: Vec<WayIn>,
}

/// A way into a map ([`SlotPresence::ways_in`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WayIn {
    /// The map left, by stem.
    pub from: String,
    /// The door they come in by.
    pub at: HexAt,
    /// The game ticks from it to their place.
    pub ticks: u32,
}

/// Whom a presence row follows ([`SlotPresence::with`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Company {
    /// The one followed.
    pub target: RunTarget,
    /// The row is of the follower's home map: it stays there while the one
    /// followed is switched off or dead.
    pub home: bool,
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

fn not_said(value: &i32) -> bool {
    *value == 0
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
    /// Said once, but said again when nothing else is left to answer
    /// (contracts 14.154).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}
