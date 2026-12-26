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
    Actor, EnableGroup, Global, Holodisk, Lock, MessageBox, Note, RecordStats, RefEntry, Region,
    StateChild, Terminal, TerminalProgram,
};
use crate::diag::Diag;

/// What an item does for a time to the damage of the player's hits: the
/// perk that its effect's script lends the player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DamageAid {
    /// The perk: two items that lend the same one do not add up.
    pub perk: FormKey,
    /// What it leaves of the damage, in percent.
    pub percent: i32,
    /// How long, in the source's seconds.
    pub seconds: u32,
}

/// What the scripts of an item's effects give the player who used it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseGift {
    /// The scripts, whose `ScriptEffectStart` blocks run.
    pub scripts: Vec<SimId>,
    /// They give the item itself back, and it does nothing else: it is kept
    /// instead.
    pub kept: bool,
}

/// What the use of an item does to its target's crippled limbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimbUse {
    /// The limbs it makes whole at once (`critter_state` bits); 0: it mends
    /// one a use.
    pub limbs: i32,
    /// It does nothing else: with none of them crippled it is kept.
    pub only: bool,
}

/// Everything the front end built, in [`SimId`] order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Module {
    /// Every text, indexed by [`super::TextId`].
    /// Each map's world-map exit grids, when some code switches fast
    /// travel (contracts 14.115).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub world_exits: BTreeMap<String, Vec<crate::fast_travel::WorldExit>>,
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
    /// The race of the player's own base record (`GetPCIsRace`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_race: Option<FormKey>,
    /// The `ACBS` figures of the actor bases.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub record_stats: BTreeMap<FormKey, RecordStats>,
    /// The actors that cannot move ([`crate::immobile`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub immobile: BTreeSet<FormKey>,
    /// Those of them the records call a robot: turrets ([`crate::aim`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub turrets: BTreeSet<FormKey>,
    /// Who may stand by the player in a fight ([`crate::helpers`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub helpers: BTreeMap<FormKey, crate::helpers::Helper>,
    /// Who guards the player and may be his enemy, with the factions that
    /// decide ([`crate::helpers`], contracts 14.173).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub guards: BTreeMap<FormKey, Vec<crate::helpers::Bond>>,
    /// Whose aggression a script sets and who may be the player's friend,
    /// likewise (contracts 14.190).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tempers: BTreeMap<FormKey, Vec<crate::helpers::Bond>>,
    /// Who meets an enemy by faction ([`crate::enemies`]).
    #[serde(default, skip_serializing_if = "crate::enemies::Enemies::is_empty")]
    pub enemies: crate::enemies::Enemies,
    /// The regions (`IsPlayerInRegion`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<FormKey, Region>,
    /// The grid places of the exterior cells.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_grids: BTreeMap<FormKey, [i32; 2]>,
    /// The report's source: everything not tied to one script.
    pub diagnostics: Vec<Diag>,
    // ---- task T5 and T6 (additive; absent in older snapshots)
    /// Per-speaker dialogues ([`crate::dialogue`]), by speaker base.
    #[serde(default)]
    pub dialogues: BTreeMap<FormKey, Dialogue>,
    /// The talking activators that speak with a person's voice or that a
    /// script asks to talk ([`crate::voices`]), by base; left out when
    /// empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub talkers: BTreeMap<FormKey, crate::ir::Talker>,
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
    /// Where scripts move a person (`MoveTo`), by placed reference: the map
    /// and elevation of each target the code names
    /// ([`crate::package_bus`]). Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moved: BTreeMap<FormKey, BTreeSet<(String, u8)>>,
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
    /// The source's skill books, each with its skill as an actor value
    /// ([`crate::item_events`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_books: BTreeMap<FormKey, u8>,
    /// The items whose use mends crippled limbs ([`crate::item_events`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limb_aids: BTreeMap<FormKey, LimbUse>,
    /// The items whose use gives something ([`crate::item_events`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub use_gifts: BTreeMap<FormKey, UseGift>,
    /// The items that change the damage of the player's hits for a time
    /// ([`crate::item_events`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub damage_aids: BTreeMap<FormKey, Vec<DamageAid>>,
    /// The perks that add to a skill book's points, with what each adds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub book_perks: BTreeMap<FormKey, i32>,
    /// The exit grid hexes on its own map of each teleport door a script
    /// activates (another script's `X.Activate`, or the door's own script
    /// outside an `OnActivate` block), by door reference
    /// ([`crate::actor_state`]): a scripted activation by the player puts
    /// the player onto one, which takes the player through the door. Left
    /// out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_exits: BTreeMap<FormKey, Vec<HexAt>>,
    /// The things whose damage the layer keeps ([`crate::destruction`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub breakables: BTreeMap<FormKey, crate::destruction::Breakable>,
    /// The explosions of their stages, those that hurt, and those scripts
    /// make.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blasts: BTreeMap<FormKey, crate::destruction::Blast>,
    /// What the explosions scripts make break.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blown: Vec<crate::destruction::Blown>,
    /// The explosions scripts make that are no quest's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own_blasts: Vec<crate::destruction::OwnBlast>,
    /// The placed things a script sets destroyed (`SetDestroyed`), and
    /// whether the state is in a global
    /// ([`crate::actor_state::DESTROYED_AV`]) or, when only the thing's own
    /// script knows it (a plant that is picked), in a local of its instance.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub destroyed: BTreeMap<FormKey, bool>,
    /// The teleport doors whose programs move their exit grids
    /// ([`crate::gates`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gates: BTreeMap<FormKey, crate::gates::Gate>,
    /// The shots scripts ask for ([`crate::shooting`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<super::ScriptedShot>,
    /// Who shoots at whom so that his `OnHit` blocks run, by the reference
    /// shot at ([`super::Aim::strikes`]). A shooter's place in the list is
    /// his number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub strikers: BTreeMap<FormKey, Vec<FormKey>>,
    /// The load doors with a script that a script activates without naming
    /// an actor ([`crate::actor_state`]): the door itself is the actor
    /// (contracts 14.106).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub asked_by_nobody: BTreeSet<FormKey>,
    /// The placed things with `OnActivate` blocks that code activates by a
    /// `ref` variable alone (contracts 14.229): only a variable that can hold
    /// one looks for its mailbox.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub held_things: BTreeSet<FormKey>,
    /// Who else than the player activates a reference whose `OnActivate`
    /// blocks ask who did, by a script (contracts 14.142): the mailbox says
    /// which of them ([`crate::actor_state`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub activators: BTreeMap<FormKey, BTreeSet<FormKey>>,
    /// Whom lines said in a talk tell an actor to attack; `None` is the
    /// player ([`crate::fights`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub talk_fights: BTreeMap<FormKey, BTreeSet<Option<FormKey>>>,
    /// The placed furniture references (base `FURN`) whose script has an
    /// `OnActivate` block, when some code reads `GetSitting`
    /// ([`crate::actor_state`]): the player sits on one when its default
    /// action runs (`codegen::activation`, the sitting model). Left out
    /// when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub furniture: BTreeSet<FormKey>,
    /// The placed beds that are the player's own ([`codegen::beds`]): their
    /// default action asks how long to sleep. Left out when empty.
    ///
    /// [`codegen::beds`]: crate::codegen
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub beds: BTreeSet<FormKey>,
    /// Unscripted water activators placed in this slice (`ACTI` `WNAM` ->
    /// `WATR` `XNAM` -> `SPEL`, contracts 14.170), by base form key. Left out
    /// when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub water_sources: BTreeMap<FormKey, crate::effects::WaterEffect>,
    /// Each speaker's scripted conversations (`crate::conversation`), by
    /// base: its dialogue packages' first, in package order, then the
    /// requests scripts make with `StartConversation`. Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conversations: BTreeMap<FormKey, Vec<crate::ir::Conversation>>,
    /// The ambient lines and who asks for them ([`crate::barks`]); left out
    /// of a snapshot when there are none.
    #[serde(default, skip_serializing_if = "crate::barks::Barks::is_empty")]
    pub barks: crate::barks::Barks,
    /// Runtime form-list and leveled-list injection state
    /// ([`crate::list_injection`]): startup no-op records, dynamic
    /// `AddFormToFormList` membership flags, and `AddItemToLeveledList`
    /// triggers and per-map container restocks. Left out when empty.
    #[serde(
        default,
        skip_serializing_if = "crate::list_injection::ListInjection::is_empty"
    )]
    pub list_injection: crate::list_injection::ListInjection,
    /// What activating a placed reference activates (`XAPR`:
    /// [`crate::activation_parents`]). Left out when empty.
    #[serde(
        default,
        skip_serializing_if = "crate::activation_parents::Activations::is_empty"
    )]
    pub activations: crate::activation_parents::Activations,
    /// Who can die by script, and by whom ([`crate::deaths`]). Left out
    /// when empty.
    #[serde(default, skip_serializing_if = "crate::deaths::Deaths::is_empty")]
    pub deaths: crate::deaths::Deaths,
    /// What dead persons' scripts still do ([`crate::afterlife`]). Left out
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub afterlives: Vec<crate::afterlife::Afterlife>,
    /// Who is dead from the start ([`crate::bodies`]). Left out when empty.
    #[serde(default, skip_serializing_if = "crate::bodies::Bodies::is_empty")]
    pub bodies: crate::bodies::Bodies,
    /// The doors to another map whose pair has one lock, both sides, each
    /// with the side whose lock state is the pair's (contracts 14.77).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lock_pairs: BTreeMap<FormKey, FormKey>,
    /// Who locks and unlocks which door by the hour (contracts 14.141).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub door_hours: Vec<super::DoorHours>,
    /// The sides of such doors that are inside: no lock holds there.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub inner_sides: BTreeSet<FormKey>,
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

/// A further object of a placed reference: a piece of it, or a hex it closes
/// (contracts 14.82).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlacedPart {
    pub elevation: u8,
    pub hex: u32,
    pub pid: u32,
    /// A closed hex: where somebody who stands on it is put when it closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<u32>,
}

/// What a mine the world laid does ([`crate::mines`], contracts 14.112).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct PlacedMine {
    /// How near somebody comes, in hexes.
    pub reach: u32,
    /// The ticks from there to the explosion, by the player's skill: at 0
    /// and at 100.
    pub delay: [u32; 2],
    /// How far the explosion goes, in hexes.
    pub blast: u32,
    /// The damage at the centre, least and most, and its kind.
    pub damage: [i32; 2],
    pub kind: i32,
    /// The experience for taking it up.
    pub experience: i32,
    /// Who laid it: a faction or a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<FormKey>,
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
    /// The critter is dead from the start, a body (index field `body`,
    /// contracts 14.88).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body: bool,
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
    /// A trigger volume's sides, when it is a box: the hexes within
    /// `trigger` it covers. Without them it covers the whole radius.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_box: Option<TriggerBox>,
    /// The people who stand outside a trigger box in the source, on a hex it
    /// covers here (contracts 14.54): on that hex they are not in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trigger_outside: Vec<FormKey>,
    /// Its further objects, shown and hidden with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PlacedPart>,
    /// It closes a way and opens and shuts when it is activated: open, it is
    /// off the map with all its parts (contracts 14.82).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens: bool,
    /// Of what opens: only a script moves it, by its animation
    /// (`X.PlayGroup Forward`, `Backward`); no hand and no activation does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub played: bool,
    /// The arrival hexes of its elevation whose traveller passes a trigger
    /// volume in the source and not here (contracts 14.109).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trigger_passed: Vec<u32>,
    /// The elevations beside its own on which people stand in a trigger
    /// volume, sorted (contracts 14.192).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trigger_storeys: Vec<u8>,
    /// A mine the world laid: what it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<PlacedMine>,
    /// What a merchant on a round carries (index field `goods`, contracts
    /// 14.182): PIDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goods: Vec<u32>,
}

impl PlacedObject {
    /// Whether people on `elevation` can stand in a trigger volume.
    pub fn trigger_reaches(&self, elevation: u8) -> bool {
        elevation == self.elevation || self.trigger_storeys.contains(&elevation)
    }

    /// Whether a trigger volume covers `hex` of its elevations.
    pub fn trigger_covers(&self, hex: u32) -> bool {
        self.trigger.is_some_and(|radius| {
            vault_formats::HexGrid::lattice_distance(self.hex as i32, hex as i32)
                .is_ok_and(|d| d <= radius as i32)
        }) && self.trigger_box.is_none_or(|b| b.covers(hex as i32))
    }
}

/// A trigger box over the hexes of a map: two pairs of parallel sides, each
/// `[a, b, c, d]`, and a hex is in the box when `|a * u + b * v + c| <= d`
/// for both, with `[u, v]` its [`TriggerBox::lattice`] coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TriggerBox {
    pub sides: [[i32; 4]; 2],
}

impl TriggerBox {
    /// A hex's place in the plane: its column, and its row counted in half
    /// rows (an even column lies half a row further down).
    pub fn lattice(hex: i32) -> [i32; 2] {
        [hex % 200, 2 * (hex / 200) + (hex + 1) % 2]
    }

    /// Whether the box covers `hex`.
    pub fn covers(&self, hex: i32) -> bool {
        let [u, v] = Self::lattice(hex);
        self.sides
            .iter()
            .all(|[a, b, c, d]| (a * u + b * v + c).abs() <= *d)
    }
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
    /// The people scripts make who have a prototype, and the references they
    /// are made at (contracts 14.163). Some stand nowhere else: they have a
    /// script and ways of their own like the placed ones.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub made: BTreeMap<FormKey, BTreeSet<FormKey>>,
    /// The walkable hexes, by map stem (task T6; the `sim` stage fills it
    /// from the map stage's walkable masks). Absent: sandbox locations get
    /// no candidates beyond their anchor, reported.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub walkable: BTreeMap<String, Vec<WalkMask>>,
    /// The hexes of each map's world-map exit grids, by map stem
    /// (contracts 14.115).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub world_exits: BTreeMap<String, Vec<HexAt>>,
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
    /// Every exit hex of a map, by map stem, as the finished map has them:
    /// doors, stairs, seams and the ways to the town map alike
    /// ([`crate::exit_places`]). May be empty: no goal is moved.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exit_hexes: BTreeMap<String, Vec<HexAt>>,
    /// The exit grids of stairs that a door of the map lies flat over, by map
    /// stem: `(door reference, grid hex)`, those of both ends, each on its
    /// own elevation ([`crate::gates`]). May be empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub door_stairs: BTreeMap<String, Vec<(FormKey, HexAt)>>,
    /// The exteriors, by map stem: a way leads from any of them to any
    /// other, which [`Self::exits`] does not list. May be empty: doors
    /// alone then join maps.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub outdoors: BTreeSet<String>,
}

/// The `[sim]` table of `foundry.toml`: build options. Every default is an
/// owner decision of spec 13 where one applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    /// sfall mode (owner decision 6: off). The front end only records it;
    /// code generation must not emit sfall words when it is off.
    pub sfall: bool,
    /// Barks as floating text ([`crate::barks`]): on (owner decision 14,
    /// reversed in parity P2).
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
    /// Whether a layer may hold empty programs in place of those that could
    /// not be compiled (contracts 14.72). Off: the `sim` stage fails and
    /// names them. For fixtures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub empty_programs: bool,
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
            hello_barks: true,
            quest_depth: 1,
            team_factions: Vec::new(),
            units_per_hex: None,
            units_per_hex_maps: BTreeMap::new(),
            empty_programs: false,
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
