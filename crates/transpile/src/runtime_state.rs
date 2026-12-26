//! Runtime state the source keeps on its records and Fallout 2 does not (a
//! middle pass, after [`crate::actor_state`]; contracts 11.11): New Vegas
//! reputations, the player's perks, faction membership a script changes,
//! faction hostility towards the player, map marker visibility, deferred
//! barter, and the level-1 resolution of the leveled actor lists a spawn
//! names.
//!
//! Every family is a campaign global ([`GlobalPurpose::Runtime`], last in
//! allocation order so that a layer gaining them keeps every other
//! global's index), allocated only for the records the module's scripts
//! and conditions really name:
//!
//! | Global | Id | Value |
//! |---|---|---|
//! | `REP_<rep>_FAME`, `REP_<rep>_INFAMY` | `SimId(Global, rep, sub::FAME / sub::INFAMY)` | points, 0 at start |
//! | `PERK_<perk>` | `SimId(Global, perk, sub::PERK)` | the player's rank of the perk, 0 none |
//! | `MEMBER_<faction>` | `SimId(Global, faction, sub::PLAYER_MEMBER)` | the player's rank + 1, 0 not a member |
//! | `<actor>_IN_<faction>` | `SimId(Actor, base, sub::ACTOR_MEMBER + ordinal)` | the actor base's rank + 1, 0 not a member; initially its record's |
//! | `HOSTILE_<faction>` | `SimId(Global, faction, sub::HOSTILITY)` | 0 as the records say, 1 enemy of the player, 2 ally of the player, 3 neutral, 4 friend of the player |
//! | `MARKER_<marker>` | `SimId(Global, marker, sub::MARKER)` | 0 hidden, 1 visible, 2 visible and travel (initially its `FNAM` flags) |
//! | `<actor>_BARTER` | `SimId(Actor, base, sub::BARTER)` | 1 while a barter opened outside dialogue waits for the next talk |
//! | `<actor>_SAY` | `SimId(Actor, base, sub::SAY)` | a line another program asked the actor to say (request ordinal + 1), 0 none |
//! | `<actor>_AGGRESSION` | `SimId(Actor, base, sub::AGGRESSION)` | the aggression a script sets, initially the record's (`AIDT`) |
//! | `<actor>_ASSISTANCE` | `SimId(Actor, base, sub::ASSISTANCE)` | the assistance a script sets, initially the record's (`AIDT`) |
//! | `OPEN_<ref>` | `SimId(Global, ref, sub::OPEN_STATE)` | 1 open, 3 closed (initially): the open state `SetOpenState` and `GetOpenState` keep for a reference the build placed no object of (an activator painted into the floor, such as a desk a terminal opens) |
//!
//! The ordinal of a faction is its rank among the factions whose
//! membership some script changes, in form order.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{
    Call, Expr, FormKey, Func, Global, GlobalPurpose, RefExpr, SimId, SimKind, Stmt, VarTy,
    global_name, script_sub, visit,
};

/// Sub codes of the runtime globals (see the module notes).
pub mod sub {
    /// Under a perk's [`super::SimKind::Global`] id: the player's rank.
    pub const PERK: u32 = 0x0001_0000;
    /// Under a reputation's id: fame points.
    pub const FAME: u32 = 0x0001_0100;
    /// Under a reputation's id: infamy points.
    pub const INFAMY: u32 = 0x0001_0101;
    /// Under a map marker reference's id: its visibility.
    pub const MARKER: u32 = 0x0001_0200;
    /// Under a faction's id: the player's membership (rank + 1).
    pub const PLAYER_MEMBER: u32 = 0x0001_0300;
    /// Under a faction's id: its hostility towards the player.
    pub const HOSTILITY: u32 = 0x0001_0301;
    /// Under an actor base's [`super::SimKind::Actor`] id: `ACTOR_MEMBER +
    /// ordinal` is its membership in runtime faction `ordinal`.
    pub const ACTOR_MEMBER: u32 = 0x0001_0400;
    /// Under an actor base's id: a barter waiting for the next talk.
    pub const BARTER: u32 = 0x0001_0500;
    /// Under an actor base's id: its aggression, when a script sets it.
    pub const AGGRESSION: u32 = 0x0001_0600;
    /// Under an actor base's id: a line another program asked it to say
    /// (the request's ordinal + 1), 0 for none.
    pub const SAY: u32 = 0x0001_0700;
    /// Under a placed reference's id: its open state, when the build placed
    /// no object of it that opens (a door or a container).
    pub const OPEN_STATE: u32 = 0x0001_0800;
    /// Under a placed reference's id: the lock state a script last gave
    /// it (`Lock` 1, `Unlock` 0; -1 none yet), applied when its map loads.
    pub const LOCK_STATE: u32 = 0x0001_0900;
    /// Under a door's id, and the numbers after it: the last look at the day
    /// of each person who locks and unlocks it.
    pub const DOOR_HOURS: u32 = 0x0001_0B00;
    /// Under an actor base's id: its assistance, when a script sets it
    /// (`0x0001_0A00` on are the days of [`crate::ir::actor_sub::ONCE_A_DAY`]).
    pub const ASSISTANCE: u32 = 0x0001_0601;
}

/// The open state's values ([`sub::OPEN_STATE`]), the source's
/// `GetOpenState` values at rest.
pub mod open_state {
    /// Open.
    pub const OPEN: i32 = 1;
    /// Closed (a reference's state at the start).
    pub const CLOSED: i32 = 3;

    /// Whether `SetOpenState` with a value opens: 1, and the state "opening"
    /// (2). 0 closes, and so do "closed" (3) and "closing" (4): the scripts
    /// that pass them say so in their comments.
    pub fn opens(value: i32) -> bool {
        !matches!(value, 0 | CLOSED | 4)
    }
}

/// Hostility values ([`sub::HOSTILITY`]).
pub mod hostility {
    /// As the records say.
    pub const SOURCE: i32 = 0;
    /// `SetEnemy` with the player's faction.
    pub const ENEMY: i32 = 1;
    /// `SetAlly` with the player's faction.
    pub const ALLY: i32 = 2;
    /// `SetEnemy` with the player's faction and the other faction's neutral
    /// flag: it makes peace. From [`ALLY`] on a member does not attack, but
    /// a very aggressive one (aggression 2 and up) attacks neutrals too.
    pub const NEUTRAL: i32 = 3;
    /// `SetAlly` with the player's faction and the other faction's friend
    /// flag: at peace as an ally is, but only who helps friends too
    /// (assistance 2) helps him ([`crate::helpers`]).
    pub const FRIEND: i32 = 4;
}

/// The actor value "Assistance".
pub const AV_ASSISTANCE: i32 = 57;

/// A perk's global.
pub fn perk_global(perk: &FormKey) -> SimId {
    SimId::new(SimKind::Global, perk.clone(), sub::PERK)
}

/// A reputation's fame (`fame`) or infamy global.
pub fn reputation_global(rep: &FormKey, fame: bool) -> SimId {
    let sub = if fame { sub::FAME } else { sub::INFAMY };
    SimId::new(SimKind::Global, rep.clone(), sub)
}

/// A map marker's global.
pub fn marker_global(marker: &FormKey) -> SimId {
    SimId::new(SimKind::Global, marker.clone(), sub::MARKER)
}

/// The open state of a reference the build placed no openable object of
/// (no object, or one that is neither a door nor a container).
pub fn open_state_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Global, reference.clone(), sub::OPEN_STATE)
}

/// The lock state a script gave a placed object ([`sub::LOCK_STATE`]).
pub fn lock_state_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Global, reference.clone(), sub::LOCK_STATE)
}

/// What the `n`-th person who locks and unlocks a door by the hour did last
/// ([`crate::door_hours`]).
pub fn door_hours_global(door: &FormKey, n: u32) -> SimId {
    SimId::new(SimKind::Global, door.clone(), sub::DOOR_HOURS + n)
}

/// The player's membership of a faction.
pub fn player_member_global(faction: &FormKey) -> SimId {
    SimId::new(SimKind::Global, faction.clone(), sub::PLAYER_MEMBER)
}

/// A faction's hostility towards the player.
pub fn hostility_global(faction: &FormKey) -> SimId {
    SimId::new(SimKind::Global, faction.clone(), sub::HOSTILITY)
}

/// An actor base's membership of runtime faction `ordinal`.
pub fn actor_member_global(base: &FormKey, ordinal: usize) -> SimId {
    SimId::new(
        SimKind::Actor,
        base.clone(),
        sub::ACTOR_MEMBER + ordinal as u32,
    )
}

/// An actor base's deferred barter flag.
pub fn barter_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Actor, base.clone(), sub::BARTER)
}

/// An actor base's aggression global.
pub fn aggression_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Actor, base.clone(), sub::AGGRESSION)
}

/// An actor base's assistance global.
pub fn assistance_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Actor, base.clone(), sub::ASSISTANCE)
}

/// An actor base's say mailbox.
pub fn say_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Actor, base.clone(), sub::SAY)
}

/// What the lowering needs beyond the globals (`Module::runtime`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RuntimeState {
    /// The pairs of factions, neither the player's, a `SetEnemy` or
    /// `SetAlly` names ([`crate::enemies`]), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faction_pairs: Vec<crate::enemies::Pair>,
    /// Each reputation the code names: its scale (`REPU` `DATA`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reputations: BTreeMap<FormKey, f32>,
    /// The factions whose membership a script changes, in ordinal order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factions: Vec<FormKey>,
    /// The player's own faction (`PlayerFaction`), when the plugin has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_faction: Option<FormKey>,
    /// Each leveled actor list a spawn names: its level-1 resolution
    /// ([`crate::items::resolve_leveled`]'s rule) to actor bases and counts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spawns: BTreeMap<FormKey, Vec<(FormKey, i32)>>,
    /// The people and animals scripts make (`PlaceAtMe`), by base.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub people: BTreeSet<FormKey>,
    /// Each form list a `GetEquipped` names: its members, nested lists
    /// flattened (each once), in order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lists: BTreeMap<FormKey, Vec<FormKey>>,
    /// The topics other programs ask each actor base to say (`X.Say`,
    /// `X.SayTo`), in topic order: a request's ordinal + 1 is its value in
    /// the base's say mailbox ([`say_global`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub says: BTreeMap<FormKey, Vec<FormKey>>,
    /// The topics each speaker base says to somebody other than the player
    /// (`SayTo`) whose lines ask who is spoken to: said with the listener's
    /// own terms (contracts 14.45). A request's value in the say mailbox is
    /// its ordinal + 1 after the topics of `says`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub heard: BTreeMap<FormKey, Vec<Heard>>,
    /// Each form type code a `RemoveAllTypedItems` names (a literal of
    /// [`TYPED_ITEM_SIGS`]): every item base of that record type, sorted;
    /// the lowering keeps those the layer has a prototype for.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub typed_items: BTreeMap<i32, Vec<FormKey>>,
    /// The containers a `RemoveAll*Items` both fills and empties again, in
    /// form order: the things a script takes and gives back. They stand on
    /// one map and are asked from others, so their contents travel with the
    /// party (contracts 14.101).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<FormKey>,
    /// The containers a `RemoveAll*Items` fills and none takes from again,
    /// in form order: the player empties them by hand. What is sent to one
    /// from another map waits in the party and is put into it when the
    /// player is on its map (contracts 14.101).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parcels: Vec<FormKey>,
    /// Each form list a `RemoveAllTypedItems` names as the items to spare,
    /// flattened.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spared: BTreeMap<FormKey, Vec<FormKey>>,
    /// Every weapon with its animation type, when some script has an
    /// `OnHit` or `OnHitWith` block: what a use with a weapon in hand asks
    /// (contracts 14.118). A list an `OnHitWith` names is in `lists`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hit_weapons: BTreeMap<FormKey, u32>,
    /// The members of the lists `IsWeaponInList` names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub weapon_lists: BTreeMap<FormKey, Vec<FormKey>>,
    /// Every faction's record relation with the player's (0 neutral, 1
    /// enemy, 2 ally, 3 friend), when some code asks `GetFactionRelation`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub player_relations: BTreeMap<FormKey, u32>,
    /// The guns scripts fire (`X.FireWeapon W`), by weapon (contracts
    /// 14.184).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub guns: BTreeMap<FormKey, BTreeMap<FormKey, Gun>>,
}

/// Which way a gun points that a script fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gun {
    /// About the vertical and up or down, in thousandths of a radian.
    pub turn: [i32; 2],
    /// What sets it off (its activation parent), on the gun's own map, and
    /// how far the gun is from that, in game units (contracts 14.229).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_off_by: Option<(FormKey, [i32; 3])>,
}

/// A topic said to one listener who is not the player.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    /// The topic.
    pub topic: FormKey,
    /// The reference spoken to.
    pub listener: FormKey,
    /// Another program asks for it, through the say mailbox.
    pub asked: bool,
    /// The conditions the listener changes, by INFO.
    pub conditions: Vec<(SimId, crate::ir::Cond)>,
}

/// The reference a `SayTo` addresses.
pub(crate) fn addressed(call: &Call) -> Option<&FormKey> {
    if !matches!(&call.func, Func::Known(id) if id.name() == "SayTo") {
        return None;
    }
    match call.args.first() {
        Some(Expr::Form(r) | Expr::Ref(RefExpr::Placed(r))) => Some(r),
        _ => None,
    }
}

/// `RemoveAllTypedItems`' form type codes (the source's record type
/// numbers) and the record signature each names: armour 24, book 25,
/// clothing 26, misc 31, weapon 40, ammo 41, key 46, aid 47.
pub const TYPED_ITEM_SIGS: &[(i32, &str)] = &[
    (24, "ARMO"),
    (25, "BOOK"),
    (26, "CLOT"),
    (31, "MISC"),
    (40, "WEAP"),
    (41, "AMMO"),
    (46, "KEYM"),
    (47, "ALCH"),
];

impl RuntimeState {
    /// Whether nothing is kept.
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// The ordinal of a runtime faction.
    pub fn ordinal(&self, faction: &FormKey) -> Option<usize> {
        self.factions.iter().position(|f| f == faction)
    }
}

/// The reputation functions (`AddReputation` ... `GetReputationThreshold`).
pub const REPUTATION_FUNCTIONS: &[&str] = &[
    "GetReputation",
    "GetReputationPct",
    "GetReputationThreshold",
    "AddReputation",
    "AddReputationExact",
    "RemoveReputation",
    "RemoveReputationExact",
    "SetReputation",
];

/// The functions that change faction membership.
pub const MEMBERSHIP_WRITES: &[&str] = &["AddToFaction", "RemoveFromFaction", "SetFactionRank"];

/// The fame and infamy thresholds, as fractions of a reputation's value
/// (the source's `fReputationThresholdOne` to `Three`; their values are
/// not in the plugin, so these are the converter's defaults).
pub const THRESHOLDS: [f32; 3] = [0.25, 0.5, 0.75];

/// The points `AddReputation` and `RemoveReputation` give for amount 1 to 5
/// (the source's `fReputationBumpVeryMinor` to `VeryMajor`; not in the
/// plugin, the converter's defaults). A larger amount is taken as points.
pub const BUMPS: [i32; 5] = [1, 3, 5, 10, 20];

/// Whose membership a write changes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Player,
    Base(FormKey),
}

fn first_form(call: &Call) -> Option<&FormKey> {
    match call.args.first() {
        Some(Expr::Form(form)) | Some(Expr::Ref(RefExpr::Placed(form))) => Some(form),
        _ => None,
    }
}

fn second_form(call: &Call) -> Option<&FormKey> {
    match call.args.get(1) {
        Some(Expr::Form(form)) | Some(Expr::Ref(RefExpr::Placed(form))) => Some(form),
        _ => None,
    }
}

fn name_of(call: &Call) -> Option<&'static str> {
    match &call.func {
        Func::Known(id) => Some(id.name()),
        Func::Unsupported { .. } => None,
    }
}

/// The actor bases a script body runs as (`SelfRef`): the actors whose
/// object script it is, the speakers of an INFO's result script, the
/// actors of a package's event script or patrol point; none for quest and stage scripts.
pub fn self_bases(pass_module: &crate::ir::Module, script: &SimId) -> Vec<FormKey> {
    let module = pass_module;
    match script.sub {
        script_sub::RECORD => module
            .actors
            .values()
            .filter(|a| a.script.as_ref() == Some(script))
            .map(|a| a.base.clone())
            .collect(),
        script_sub::INFO_BEGIN | script_sub::INFO_END => {
            let info = SimId::of(SimKind::Info, &script.form);
            module
                .dialogues
                .values()
                .filter(|d| d.nodes.iter().any(|n| n.info == info))
                .map(|d| d.speaker.clone())
                .collect()
        }
        script_sub::PACKAGE_BEGIN | script_sub::PACKAGE_END | script_sub::PACKAGE_CHANGE => {
            let package = SimId::of(SimKind::Package, &script.form);
            module
                .actors
                .values()
                .filter(|a| a.packages.contains(&package))
                .map(|a| a.base.clone())
                .collect()
        }
        script_sub::PATROL_POINT => crate::packages::patrollers(module, script),
        _ => Vec::new(),
    }
}

/// Whether a script body runs inside a dialogue (an INFO's result script).
pub fn in_dialogue(script: &SimId) -> bool {
    matches!(script.sub, script_sub::INFO_BEGIN | script_sub::INFO_END)
}

/// The base of a placed reference.
fn base_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.names
        .ref_base(reference)
        .cloned()
        .or_else(|| pass.placement(reference).and_then(|o| o.base.clone()))
        .or_else(|| pass.source.refs.get(reference).and_then(|r| r.base.clone()))
}

fn whom(pass: &Pass<'_>, on: &Option<RefExpr>, selves: &[FormKey]) -> Vec<Who> {
    match on {
        None | Some(RefExpr::SelfRef) => selves.iter().cloned().map(Who::Base).collect(),
        Some(RefExpr::Player) => vec![Who::Player],
        Some(RefExpr::Placed(r)) if pass.names.is_player(r) => vec![Who::Player],
        Some(RefExpr::Placed(r)) => base_of(pass, r).map(Who::Base).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// What the code names, collected before anything is allocated.
#[derive(Default)]
struct Named {
    reputations: BTreeSet<FormKey>,
    perks: BTreeSet<FormKey>,
    markers: BTreeSet<FormKey>,
    members: BTreeSet<(FormKey, Who)>,
    hostile: BTreeSet<FormKey>,
    /// The pairs of other factions `SetEnemy` and `SetAlly` name.
    pairs: BTreeSet<crate::enemies::Pair>,
    barter: BTreeSet<FormKey>,
    spawns: BTreeSet<FormKey>,
    /// Forms spawned that are no list.
    spawned: BTreeSet<FormKey>,
    lists: BTreeSet<FormKey>,
    aggression: BTreeSet<FormKey>,
    assistance: BTreeSet<FormKey>,
    says: BTreeSet<(FormKey, FormKey)>,
    /// Speaker base, topic, listener, and whether another program asks.
    said_to: BTreeSet<(FormKey, FormKey, FormKey, bool)>,
    open_states: BTreeSet<FormKey>,
    locks: BTreeSet<FormKey>,
    typed_items: BTreeSet<i32>,
    /// The references a `RemoveAll*Items` takes from, and gives to.
    emptied: BTreeSet<FormKey>,
    filled: BTreeSet<FormKey>,
    spare_lists: BTreeSet<FormKey>,
    player_factions: bool,
}

/// Whether the build placed an object of `reference` on some map.
fn has_object(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placed
        .get(reference)
        .is_some_and(|all| all.iter().any(|o| !o.marker && o.object_id.is_some()))
}

/// Whether the build placed an object of `reference` that keeps its own
/// open state: a door or a container, which the engine opens and closes
/// (`obj_open`, `obj_is_open`), or a critter (as before). An
/// activator, a terminal or other scenery (a desk that slides aside, a
/// switch) has no open state in Fallout 2, so its source state is kept in
/// its open state global as for a reference with no object. One that opens a
/// way (`PlacedObject::opens`) keeps its state as a door does.
fn has_openable_object(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placed.get(reference).is_some_and(|all| {
        all.iter().any(|o| {
            !o.marker
                && o.object_id.is_some()
                && (o.opens
                    || matches!(
                        o.kind,
                        crate::ir::PlacedKind::Door
                            | crate::ir::PlacedKind::Container
                            | crate::ir::PlacedKind::Critter
                    ))
        })
    })
}

impl Named {
    fn call(&mut self, pass: &Pass<'_>, call: &Call, selves: &[FormKey], dialogue: bool) {
        let Some(name) = name_of(call) else { return };
        if name == "RemoveAllTypedItems"
            && let Some(Expr::Int(code)) = call.args.get(3)
            && TYPED_ITEM_SIGS.iter().any(|(c, _)| c == code)
        {
            self.typed_items.insert(*code);
        }
        if matches!(name, "RemoveAllItems" | "RemoveAllTypedItems") {
            if let Some(Expr::Ref(RefExpr::Placed(to))) = call.args.first() {
                self.filled.insert(to.clone());
            }
            match &call.on {
                Some(RefExpr::Placed(from)) => {
                    self.emptied.insert(from.clone());
                }
                None | Some(RefExpr::SelfRef) => self.emptied.extend(selves.iter().cloned()),
                _ => {}
            }
            if let Some(Expr::Form(list) | Expr::Ref(RefExpr::Placed(list))) = call.args.get(4) {
                self.spare_lists.insert(list.clone());
            }
        }
        if REPUTATION_FUNCTIONS.contains(&name) {
            if let Some(rep) = first_form(call)
                && pass.source.reputations.contains_key(rep)
            {
                self.reputations.insert(rep.clone());
            }
            return;
        }
        match name {
            "HasPerk" | "AddPerk" | "RemovePerk" => {
                if let Some(perk) = first_form(call)
                    && pass.names.sig(perk) == Some("PERK")
                {
                    self.perks.insert(perk.clone());
                }
            }
            "ShowMap" => {
                if let Some(marker) = first_form(call) {
                    self.markers.insert(marker.clone());
                }
            }
            "GetMapMarkerVisible" => {
                if let Some(RefExpr::Placed(marker)) = &call.on {
                    self.markers.insert(marker.clone());
                }
            }
            "GetOpenState" | "SetOpenState" => {
                if let Some(RefExpr::Placed(r)) = &call.on
                    && !pass.names.is_player(r)
                    && !has_openable_object(pass, r)
                {
                    self.open_states.insert(r.clone());
                }
            }
            "Lock" | "Unlock" => {
                if let Some(RefExpr::Placed(r)) = &call.on
                    && has_object(pass, r)
                {
                    self.locks.insert(r.clone());
                }
            }
            // One known at run time only may be the player.
            "GetInFaction" | "GetFactionRank"
                if matches!(
                    call.on,
                    Some(RefExpr::Player | RefExpr::Var(_) | RefExpr::Action)
                ) =>
            {
                self.player_factions = true;
            }
            n if MEMBERSHIP_WRITES.contains(&n) => {
                if let Some(faction) = first_form(call)
                    && pass.names.sig(faction) == Some("FACT")
                {
                    for who in whom(pass, &call.on, selves) {
                        self.members.insert((faction.clone(), who));
                    }
                }
            }
            "SetEnemy" | "SetAlly" => {
                let player = player_faction(pass);
                if let (Some(a), Some(b)) = (first_form(call), second_form(call))
                    && a != b
                    && [a, b]
                        .iter()
                        .all(|f| Some(*f) != player.as_ref() && pass.names.sig(f) == Some("FACT"))
                {
                    self.pairs.insert(crate::enemies::pair(a, b));
                }
                if let (Some(a), Some(b), Some(player)) =
                    (first_form(call), second_form(call), player.as_ref())
                {
                    let other = if a == player { b } else { a };
                    if (a == player) != (b == player) && pass.names.sig(other) == Some("FACT") {
                        self.hostile.insert(other.clone());
                    }
                }
            }
            "ShowBarterMenu" if !dialogue => {
                for who in whom(pass, &call.on, selves) {
                    if let Who::Base(base) = who {
                        self.barter.insert(base);
                    }
                }
            }
            "SetActorValue" | "ModActorValue"
                if matches!(call.args.first(), Some(Expr::Int(0))) =>
            {
                for who in whom(pass, &call.on, selves) {
                    if let Who::Base(base) = who {
                        self.aggression.insert(base);
                    }
                }
            }
            "SetActorValue" | "ModActorValue" if matches!(call.args.first(), Some(Expr::Int(av)) if *av == AV_ASSISTANCE) => {
                for who in whom(pass, &call.on, selves) {
                    if let Who::Base(base) = who {
                        self.assistance.insert(base);
                    }
                }
            }
            "Say" | "SayTo" => {
                let topic = match (name, call.args.as_slice()) {
                    ("Say", [Expr::Form(t), ..]) | ("SayTo", [_, Expr::Form(t), ..]) => t,
                    _ => return,
                };
                let listener = addressed(call).filter(|r| !pass.names.is_player(r));
                let topic_id = SimId::of(SimKind::Topic, topic);
                let asked = match &call.on {
                    Some(RefExpr::Placed(_)) => true,
                    None | Some(RefExpr::SelfRef) if listener.is_some() => false,
                    _ => return,
                };
                for who in whom(pass, &call.on, selves) {
                    let Who::Base(base) = who else {
                        continue;
                    };
                    if !pass
                        .module
                        .dialogues
                        .get(&base)
                        .is_some_and(|d| d.topics.contains_key(&topic_id))
                    {
                        continue;
                    }
                    match listener {
                        Some(r) => {
                            self.said_to.insert((base, topic.clone(), r.clone(), asked));
                        }
                        None => {
                            self.says.insert((base, topic.clone()));
                        }
                    }
                }
            }
            "GetEquipped" => {
                if let Some(list) = first_form(call)
                    && pass.names.form_list(list).is_some()
                {
                    self.lists.insert(list.clone());
                }
            }
            "PlaceLeveledActorAtMe" | "PlaceAtMe" => {
                if let Some(form) = first_form(call) {
                    if pass.source.leveled_actors.contains_key(form) {
                        self.spawns.insert(form.clone());
                    } else {
                        self.spawned.insert(form.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// The player's faction: the `FACT` named `PlayerFaction`.
/// The player's own faction (`PlayerFaction`), when the plugins have it.
pub(crate) fn player_faction(pass: &Pass<'_>) -> Option<FormKey> {
    pass.source
        .names
        .iter()
        .find(|n| n.sig == "FACT" && n.editor_id.eq_ignore_ascii_case("PlayerFaction"))
        .map(|n| n.form.clone())
}

/// Whether some code asks what weapon somebody has out.
fn asks_drawn_weapon(pass: &Pass<'_>) -> bool {
    crate::ir::visit::module_bodies(pass.module)
        .iter()
        .flat_map(|(_, body)| crate::ir::visit::calls_in_stmts(body))
        .any(|c| {
            matches!(&c.func, Func::Known(id)
                if matches!(id.name(), "IsWeaponOut" | "GetWeaponAnimType" | "IsWeaponInList"))
        })
}

fn editor_id(pass: &Pass<'_>, form: &FormKey) -> String {
    pass.source
        .names
        .binary_search_by(|n| n.form.cmp(form))
        .ok()
        .and_then(|i| pass.source.names.get(i))
        .map(|n| n.editor_id.clone())
        .or_else(|| {
            pass.source
                .names
                .iter()
                .find(|n| &n.form == form)
                .map(|n| n.editor_id.clone())
        })
        .unwrap_or_else(|| form.as_str().to_owned())
}

fn add(pass: &mut Pass<'_>, id: SimId, name: String, initial: i32) {
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Runtime,
        name: global_name(&name),
        ty: VarTy::Int,
        initial,
    });
}

fn calls_in_body<'a>(body: &'a [Stmt], out: &mut Vec<&'a Call>) {
    out.extend(visit::calls_in_stmts(body));
    visit::exprs_in_stmts(body, &mut |e| {
        if let Expr::Call(call) = e {
            out.push(call);
        }
    });
}

/// Allocates the runtime globals the module's code names and records
/// `Module::runtime`.
pub fn compile(pass: &mut Pass<'_>) {
    let mut named = Named::default();
    let bodies: Vec<(SimId, Vec<Stmt>)> = visit::module_bodies(pass.module)
        .into_iter()
        .map(|(id, body)| (id.clone(), body.to_vec()))
        .collect();
    for (script, body) in &bodies {
        let selves = self_bases(pass.module, script);
        let dialogue = in_dialogue(script);
        let mut calls = Vec::new();
        calls_in_body(body, &mut calls);
        for call in calls {
            named.call(pass, call, &selves, dialogue);
        }
    }
    let conditions: Vec<crate::ir::Cond> = visit::module_conditions(pass.module)
        .into_iter()
        .cloned()
        .collect();
    for cond in &conditions {
        let mut calls: Vec<Call> = Vec::new();
        visit::exprs_in_cond(cond, &mut |e| {
            if let Expr::Call(call) = e {
                calls.push((**call).clone());
            }
        });
        for call in &calls {
            named.call(pass, call, &[], true);
        }
    }

    let mut state = RuntimeState {
        player_faction: if named.hostile.is_empty() && !named.player_factions {
            None
        } else {
            player_faction(pass)
        },
        faction_pairs: named.pairs.iter().cloned().collect(),
        ..RuntimeState::default()
    };
    for rep in &named.reputations {
        let value = pass.source.reputations.get(rep).map_or(0.0, |r| r.value);
        state.reputations.insert(rep.clone(), value);
        let edid = editor_id(pass, rep);
        add(
            pass,
            reputation_global(rep, true),
            format!("REP_{edid}_FAME"),
            0,
        );
        add(
            pass,
            reputation_global(rep, false),
            format!("REP_{edid}_INFAMY"),
            0,
        );
    }
    for perk in &named.perks {
        let edid = editor_id(pass, perk);
        add(pass, perk_global(perk), format!("PERK_{edid}"), 0);
    }
    for marker in &named.markers {
        let initial = pass
            .source
            .map_markers
            .get(marker)
            .map_or(0, |m| match m.flags & 0x03 {
                0 => 0,
                0x01 => 1,
                _ => 2,
            });
        let edid = editor_id(pass, marker);
        add(
            pass,
            marker_global(marker),
            format!("MARKER_{edid}"),
            initial,
        );
    }
    for reference in &named.open_states {
        let edid = editor_id(pass, reference);
        add(
            pass,
            open_state_global(reference),
            format!("OPEN_{edid}"),
            open_state::CLOSED,
        );
    }
    let locked: BTreeSet<FormKey> = named
        .locks
        .iter()
        .map(|r| pass.module.lock_pairs.get(r).unwrap_or(r).clone())
        .collect();
    for reference in &locked {
        let edid = editor_id(pass, reference);
        add(
            pass,
            lock_state_global(reference),
            format!("LOCK_{edid}"),
            -1,
        );
    }
    let factions: BTreeSet<FormKey> = named.members.iter().map(|(f, _)| f.clone()).collect();
    state.factions = factions.into_iter().collect();
    for (faction, who) in &named.members {
        let fname = editor_id(pass, faction);
        match who {
            Who::Player => {
                add(
                    pass,
                    player_member_global(faction),
                    format!("MEMBER_{fname}"),
                    0,
                );
            }
            Who::Base(base) => {
                let Some(ordinal) = state.ordinal(faction) else {
                    continue;
                };
                let initial = pass
                    .module
                    .actors
                    .get(base)
                    .and_then(|a| a.factions.iter().find(|(f, _)| f == faction))
                    .map_or(0, |(_, rank)| i32::from(*rank).max(0) + 1);
                let aname = pass
                    .module
                    .actors
                    .get(base)
                    .and_then(|a| a.editor_id.clone())
                    .unwrap_or_else(|| editor_id(pass, base));
                add(
                    pass,
                    actor_member_global(base, ordinal),
                    format!("{aname}_IN_{fname}"),
                    initial,
                );
            }
        }
    }
    for faction in &named.hostile {
        let fname = editor_id(pass, faction);
        add(
            pass,
            hostility_global(faction),
            format!("HOSTILE_{fname}"),
            hostility::SOURCE,
        );
    }
    for base in &named.barter {
        if !pass.module.actors.contains_key(base) {
            continue;
        }
        let aname = editor_id(pass, base);
        add(pass, barter_global(base), format!("{aname}_BARTER"), 0);
    }
    for base in &named.aggression {
        let Some(actor) = pass.module.actors.get(base) else {
            continue;
        };
        let initial = actor.ai.map_or(0, |ai| i32::from(ai.aggression));
        let aname = editor_id(pass, base);
        add(
            pass,
            aggression_global(base),
            format!("{aname}_AGGRESSION"),
            initial,
        );
    }
    for base in &named.assistance {
        let Some(actor) = pass.module.actors.get(base) else {
            continue;
        };
        let initial = actor.ai.map_or(0, |ai| i32::from(ai.assistance));
        let aname = editor_id(pass, base);
        add(
            pass,
            assistance_global(base),
            format!("{aname}_ASSISTANCE"),
            initial,
        );
    }
    for list in &named.spawns {
        if let Some(resolved) = crate::items::resolve_leveled(&pass.source.leveled_actors, list) {
            state.spawns.insert(list.clone(), resolved);
        }
    }
    let listed = state.spawns.values().flatten().map(|(base, _)| base);
    let spawned: BTreeSet<&FormKey> = listed.chain(&named.spawned).collect();
    let names = pass.source.names.iter();
    let people = names.filter(|n| matches!(n.sig.as_str(), "NPC_" | "CREA"));
    state.people = people
        .filter(|n| spawned.contains(&n.form))
        .map(|n| n.form.clone())
        .collect();
    // A topic said to somebody else than the player: with the listener's own
    // terms where its lines ask for them, else as any other request.
    if !named.said_to.is_empty() {
        let dynamic = crate::dialogue::dynamic_factions(pass);
        for (base, topic, listener, asked) in std::mem::take(&mut named.said_to) {
            let conditions = heard_conditions(pass, &base, &topic, &listener, &dynamic);
            if conditions.is_empty() {
                if asked {
                    named.says.insert((base, topic));
                }
                continue;
            }
            let list = state.heard.entry(base).or_default();
            match list
                .iter_mut()
                .find(|h| h.topic == topic && h.listener == listener)
            {
                Some(h) => h.asked |= asked,
                None => list.push(Heard {
                    topic,
                    listener,
                    asked,
                    conditions,
                }),
            }
        }
    }
    for (base, topic) in &named.says {
        state
            .says
            .entry(base.clone())
            .or_default()
            .push(topic.clone());
    }
    let asked: BTreeSet<&FormKey> = state
        .says
        .keys()
        .chain(
            state
                .heard
                .iter()
                .filter(|(_, list)| list.iter().any(|h| h.asked))
                .map(|(base, _)| base),
        )
        .collect();
    for base in asked {
        let aname = editor_id(pass, base);
        add(pass, say_global(base), format!("{aname}_SAY"), 0);
    }
    for list in &named.lists {
        state.lists.insert(list.clone(), flatten(pass, list));
    }
    let events: Vec<crate::ir::Event> = pass
        .module
        .scripts
        .values()
        .flat_map(|s| s.blocks.iter().map(|b| b.event.clone()))
        .collect();
    for event in &events {
        if let crate::ir::Event::OnHitWith { weapon: Some(w) } = event
            && pass.names.form_list(w).is_some()
        {
            state.lists.insert(w.clone(), flatten(pass, w));
        }
    }
    if events.iter().any(|e| {
        matches!(
            e,
            crate::ir::Event::OnHit { .. } | crate::ir::Event::OnHitWith { .. }
        )
    }) || asks_drawn_weapon(pass)
    {
        state.hit_weapons = pass
            .source
            .weapons
            .iter()
            .map(|(form, w)| (form.clone(), w.animation_type))
            .collect();
    }
    let asked: Vec<FormKey> = crate::ir::visit::module_bodies(pass.module)
        .iter()
        .flat_map(|(_, body)| crate::ir::visit::calls_in_stmts(body))
        .filter(|c| matches!(&c.func, Func::Known(id) if id.name() == "IsWeaponInList"))
        .filter_map(|c| match c.args.first() {
            Some(Expr::Form(list) | Expr::Ref(RefExpr::Placed(list))) => Some(list.clone()),
            _ => None,
        })
        .collect();
    for list in asked {
        state
            .weapon_lists
            .insert(list.clone(), flatten(pass, &list));
    }
    let asked = crate::ir::visit::module_bodies(pass.module)
        .iter()
        .flat_map(|(_, body)| crate::ir::visit::calls_in_stmts(body))
        .any(|c| matches!(&c.func, Func::Known(id) if id.name() == "GetFactionRelation"));
    if asked && let Some(player) = player_faction(pass) {
        for (faction, row) in &pass.source.factions {
            // Either side's word.
            let own = row.relations.iter().find(|r| r.other == player);
            let theirs = pass.source.factions.get(&player);
            let theirs = theirs.and_then(|p| p.relations.iter().find(|r| &r.other == faction));
            let says = own.or(theirs).and_then(|r| r.reaction).unwrap_or(0);
            state.player_relations.insert(faction.clone(), says);
        }
    }
    for code in &named.typed_items {
        if let Some((_, sig)) = TYPED_ITEM_SIGS.iter().find(|(c, _)| c == code) {
            state
                .typed_items
                .insert(*code, pass.names.forms_with_sig(sig));
        }
    }
    let person = |r: &FormKey| {
        crate::actor_state::is_critter(pass, r)
            || pass
                .module
                .actors
                .values()
                .any(|a| a.placements.contains(r))
    };
    state.stores = named
        .filled
        .intersection(&named.emptied)
        .filter(|r| !person(r))
        .cloned()
        .collect();
    state.parcels = named
        .filled
        .difference(&named.emptied)
        .filter(|r| !person(r))
        .cloned()
        .collect();
    for list in &named.spare_lists {
        state.spared.insert(list.clone(), flatten(pass, list));
    }
    state.guns = crate::actor_state::guns(pass);
    pass.module.runtime = state;
}

/// The conditions of `topic`'s lines, as `speaker` says them, that differ
/// when `listener` hears them instead of the player.
fn heard_conditions(
    pass: &Pass<'_>,
    speaker: &FormKey,
    topic: &FormKey,
    listener: &FormKey,
    dynamic: &BTreeMap<FormKey, BTreeSet<FormKey>>,
) -> Vec<(SimId, crate::ir::Cond)> {
    let Some(dialogue) = pass.module.dialogues.get(speaker) else {
        return Vec::new();
    };
    let topic = SimId::of(SimKind::Topic, topic);
    let facts = crate::conversation::listener_facts(pass, listener, dynamic);
    dialogue
        .nodes
        .iter()
        .filter(|n| n.topic == topic)
        .filter_map(|n| {
            let heard = crate::conversation::heard_by(&n.condition, &facts);
            (heard != crate::cond::simplify(&n.condition)).then(|| (n.info.clone(), heard))
        })
        .collect()
}

/// The members of a form list, nested lists flattened (each list once),
/// in order, without repeats.
fn flatten(pass: &Pass<'_>, list: &FormKey) -> Vec<FormKey> {
    let mut out: Vec<FormKey> = Vec::new();
    let mut seen: BTreeSet<FormKey> = BTreeSet::new();
    let mut pending: Vec<FormKey> = vec![list.clone()];
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        match pass.names.form_list(&current) {
            Some(members) => pending.extend(members.iter().rev().cloned()),
            None => {
                if !out.contains(&current) {
                    out.push(current);
                }
            }
        }
    }
    out
}

/// The fame or infamy level 0 to 3 of `points` on a reputation of scale
/// `value`: how many of [`THRESHOLDS`] it reaches.
pub fn level(points: i32, value: f32) -> i32 {
    THRESHOLDS
        .iter()
        .filter(|t| points as f32 >= (value * **t).max(1.0))
        .count() as i32
}

/// `GetReputationThreshold rep kind`'s value for fame and infamy levels `f`
/// and `i` (0 to 3, [`level`]): 1 to 6 on the kind's axis, as the games'
/// own conditions compare it (kind 0 the neutral, mixed standing; 1 the
/// good, fame-led; 2 the bad, infamy-led): 1 when the kind's side has no
/// level, rising with that side's level and with its lead over the other
/// side. The converter's rule (contracts 11.11).
pub fn threshold(kind: i32, f: i32, i: i32) -> i32 {
    let value = match kind {
        1 => 1 + f + (f - i).max(0),
        2 => 1 + i + (i - f).max(0),
        _ => 1 + 2 * f.min(i),
    };
    value.clamp(1, 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every global kept under an actor base's id has its own number: the
    /// codes stand in three modules, each with a run of its own length.
    #[test]
    fn the_globals_of_a_person_have_their_own_numbers() {
        use crate::ir::actor_sub;
        let mut runs = [
            ("kills", actor_sub::KILLS, 1),
            ("faction", actor_sub::FACTION, 0x100),
            ("once a day", actor_sub::ONCE_A_DAY, 0x100),
            ("member", sub::ACTOR_MEMBER, 0x100),
            ("barter", sub::BARTER, 1),
            ("aggression", sub::AGGRESSION, 1),
            ("assistance", sub::ASSISTANCE, 1),
            ("say", sub::SAY, 1),
            ("mailbox", crate::conversation::MAILBOX_SUB, 1),
        ];
        runs.sort_by_key(|&(_, first, _)| first);
        for pair in runs.windows(2) {
            let [(a, first, length), (b, next, _)] = pair else {
                unreachable!()
            };
            assert!(first + length <= *next, "{a} and {b} share {next:#x}");
        }
    }

    #[test]
    fn levels_and_thresholds() {
        assert_eq!(level(0, 80.0), 0);
        assert_eq!(level(20, 80.0), 1);
        assert_eq!(level(40, 80.0), 2);
        assert_eq!(level(60, 80.0), 3);
        // A small scale still needs a point.
        assert_eq!(level(0, 1.0), 0);
        assert_eq!(threshold(1, 0, 0), 1);
        assert_eq!(threshold(1, 3, 0), 6);
        assert_eq!(threshold(1, 2, 0), 5);
        assert_eq!(threshold(2, 0, 3), 6);
        assert_eq!(threshold(0, 0, 0), 1);
        assert_eq!(threshold(0, 2, 2), 5);
        assert_eq!(threshold(1, 1, 1), 2);
    }
}
