//! The scenario file of `mojave-convert test-story` (contracts 13.3): a
//! declarative JSON list of steps and assertions. It carries no game data:
//! form ids, editor ids, map stems, menu labels and numbers only. Names
//! resolve through the build's own tables (`super::index`).
//!
//! The parser is strict: an unknown key, a wrong type, a missing field or
//! a value out of range is an error that names the step (by number and
//! `name`) and the key.

use serde_json::{Map, Value};

/// The most steps a scenario may have, each repeat of a fight counted. One
/// run through the main story, from birth on, is one scenario.
pub const MAX_STEPS: usize = 3000;
/// The most ticks one step may wait (about ten minutes of game time).
pub const MAX_WAIT: u32 = 40_000;

/// A parsed scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    pub name: String,
    pub description: Option<String>,
    /// `fo3` or `fnv`: checked against the build's game when given.
    pub game: Option<String>,
    /// The map the new game starts on (a stem); the layer's start map
    /// when absent.
    pub start_map: Option<String>,
    /// The premade character taken on the selection screen (0, 1 or 2).
    pub premade: u32,
    /// A played run (`"no_shortcuts": true`): the loader refuses every
    /// shortcut step ([`SHORTCUTS`]), so the run shows what a player gets
    /// from a new game with the engine's own actions only.
    pub no_shortcuts: bool,
    /// Simulated health (`"simulated_health": true`, contracts 13.9): the
    /// hero does not die, every place where they would have is an obstacle
    /// of the run. Never together with `no_shortcuts`.
    pub simulated_health: bool,
    pub steps: Vec<Step>,
}

/// One step, with its optional label and wait.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// One-based position in the file.
    pub number: usize,
    pub name: Option<String>,
    /// Ticks (16 ms) to wait after the step; the action's default when
    /// absent.
    pub wait: Option<u32>,
    /// The screen a `key` or `click` is meant for (`world_map`): without
    /// it, one sent with the world map open fails (it is meant for a map).
    pub on_world_map: bool,
    /// A `walk` that is meant to be broken off (`may_stop`): it passes
    /// wherever it ends.
    pub may_stop: bool,
    /// A `walk` at a run (`run`), as with the running switch on.
    pub run: bool,
    /// A `talk`'s other person (`or`), who may have begun a dialogue with
    /// the player before the talk was asked for: two guards with one
    /// greeting, of whom either comes up first.
    pub or: Option<Ref>,
    pub action: Action,
}

impl Step {
    /// `"<n> <name or kind>"`.
    pub fn label(&self) -> String {
        format!(
            "{:>2} {}",
            self.number,
            self.name
                .clone()
                .unwrap_or_else(|| self.action.kind().to_owned())
        )
    }
}

/// A reference to a placed object: a form key (`fallout3.esm:003f91`),
/// `editor:<EditorId>` (the reference's own editor id) or
/// `base:<EditorId>` (its base's).
pub type Ref = String;

/// Where a walk or teleport goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Next to a placed object (a walkable hex near its hex).
    Near(Ref),
    /// A hex of the current map, on `elevation` (the player's own when
    /// absent).
    Hex { hex: i32, elevation: Option<u8> },
}

/// How a value is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
}

impl Compare {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "eq" => Self::Eq,
            "ne" => Self::Ne,
            "ge" => Self::Ge,
            "gt" => Self::Gt,
            "le" => Self::Le,
            "lt" => Self::Lt,
            _ => return None,
        })
    }
    pub fn holds(self, got: i64, want: i64) -> bool {
        match self {
            Self::Eq => got == want,
            Self::Ne => got != want,
            Self::Ge => got >= want,
            Self::Gt => got > want,
            Self::Le => got <= want,
            Self::Lt => got < want,
        }
    }
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Ge => ">=",
            Self::Gt => ">",
            Self::Le => "<=",
            Self::Lt => "<",
        }
    }
}

/// A world map area: its number in the layer's `data/city.txt`, or a name
/// (the area's `area_name` there; with a `world-areas.json` in the build,
/// also its map marker's editor id or form key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AreaRef {
    Number(u32),
    Name(String),
}

impl std::fmt::Display for AreaRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::Name(name) => write!(f, "\"{name}\""),
        }
    }
}

/// The highest area number a scenario may name (`city.txt` sections are
/// numbered with two or three digits).
pub const MAX_AREA: u32 = 999;

/// A campaign global, by its name in the layer's `vault13.gam` or its
/// index.
#[derive(Debug, Clone, PartialEq)]
pub enum GlobalRef {
    Name(String),
    Index(u32),
}

/// How many of an item: a number, or `None` for all of it.
pub type Count = Option<u32>;

/// What a `loot` step takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Take {
    /// The loot screen's Take All button.
    Everything,
    Item {
        item: Ref,
        count: Count,
    },
}

/// When and with what the player heals himself in a [`Action::Fight`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heal {
    /// Below this percentage of his most hit points.
    pub below: u32,
    /// The item, used from the inventory screen.
    pub with: Ref,
}

/// Where an `equip` step puts an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The inventory screen's item 1 (the left hand).
    Item1,
    /// Its item 2 (the right hand).
    Item2,
    Armour,
}

impl Slot {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "item1" => Self::Item1,
            "item2" => Self::Item2,
            "armor" | "armour" => Self::Armour,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Item1 => "item 1",
            Self::Item2 => "item 2",
            Self::Armour => "the armour slot",
        }
    }
}

/// When a skill step has worked.
#[derive(Debug, Clone, PartialEq)]
pub enum Until {
    /// The target's lock is open.
    Unlocked,
    /// The terminal's skill lock is passed.
    Hacked,
    /// A campaign global holds.
    Global {
        global: GlobalRef,
        compare: Compare,
        value: i32,
    },
    /// The engine carried the use out (one use, nothing to wait for).
    Used,
}

/// What a step does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Only waits.
    Wait,
    /// A debug teleport of the player (setup, not play).
    Teleport(Place),
    /// The player walks there (the engine's own route, as a click).
    Walk(Place),
    /// Use, talk to or look at a placed object (the engine's own action,
    /// as a click on it).
    Use(Ref),
    Talk(Ref),
    Look(Ref),
    /// Pick a placed item up off the ground (the engine's own pick-up
    /// action, as a click on it with the pick-up verb).
    Pickup(Ref),
    /// A dialogue option, numbered from 1 as shown; `None` ends the
    /// dialogue (Esc).
    Dialogue {
        choice: Option<u32>,
        /// The words the option must hold (compared with the run's pictures
        /// after it, not by the runner).
        says: Option<String>,
    },
    /// A reader menu entry: its number key (from 1) and/or its label.
    Reader {
        entry: Option<u32>,
        label: Option<String>,
    },
    /// Esc on the screen in front, `times` times. With fewer open the step
    /// fails, unless `if_open` says that this may be so.
    Close {
        times: u32,
        if_open: bool,
    },
    /// A key press (winit key name, such as `Escape` or `Digit1`).
    Key(String),
    /// A left-button press and release at a point of the 640x480 screen
    /// (the run's surface), as on a screen's buttons: the character
    /// editor's tag and trait buttons, for instance.
    Click {
        x: u32,
        y: u32,
        /// Dragged to this point before the release, as an item is into
        /// a hand of the inventory screen.
        to: Option<(u32, u32)>,
    },
    /// Open a container or a body and take from it on the loot screen.
    Loot {
        target: Ref,
        take: Take,
        /// A fight that begins on the way is no fault (`may_be_cut`).
        may_be_cut: bool,
    },
    /// Drag a carried item into a slot of the inventory screen: the armour
    /// slot for armour, else the active hand, when `slot` is absent.
    Equip {
        item: Ref,
        slot: Option<Slot>,
    },
    /// Use a carried item: the Use entry of its menu on the inventory
    /// screen, or, held in the active hand, the bar's item button.
    UseItem {
        item: Ref,
        from_hand: bool,
        /// Only when the player's hit points are below this percentage of
        /// the most he can have, else the step does nothing.
        only_below: Option<u32>,
        /// Only when a limb of his is crippled, else the step does nothing.
        if_injured: bool,
    },
    /// Trade on the barter screen of the dialogue that is open: what to buy
    /// and what to sell, the difference paid or taken in `caps` (the item
    /// that is the game's money).
    Barter {
        buy: Vec<(Ref, Count)>,
        sell: Vec<(Ref, Count)>,
        caps: Option<Ref>,
    },
    /// A skill on an object (`pick_lock`, `hack`, `use_skill`), on the
    /// player without a `target`, again until it has worked, at most
    /// `tries` times.
    Skill {
        kind: &'static str,
        skill: u32,
        target: Option<Ref>,
        tries: u32,
        until: Until,
    },
    /// A map transition by debug teleport: to `map`, near an object or on
    /// a hex, else at its default entrance.
    GotoMap {
        map: String,
        place: Option<Place>,
    },
    /// Walk onto an exit grid of the current map that leads to `to` (a
    /// map stem, or `town_map` / `world_map`); with `via` (a door or other
    /// reference of the current map), the grid nearest it first, when
    /// several lead there; with `to_elevation`, only a grid that arrives
    /// on that elevation (a stair of the same map leads both up and down).
    Exit {
        to: String,
        via: Option<Ref>,
        to_elevation: Option<u8>,
    },
    /// Hand the player's turns to the engine's autoplay tactician until
    /// combat ends (the replay `fight` command, engine `3b6bc25`). Played,
    /// not a shortcut. `expect` is the result wanted ([`FIGHT_RESULTS`]), or
    /// [`FIGHT_ALIVE`] where no fight may start; without it one must, and
    /// the player come out alive (`won` or `ended`). `end_combat`: the player
    /// then presses Enter ("end combat"), so that a fight nobody can reach
    /// the other in may end; such a standstill is no failure, since another
    /// fight of the same step follows. `target`: whom the fight is for; the
    /// step fails when it still lives afterwards (after the last fight of a
    /// repeated step), unless `target_may_live`.
    Fight {
        max_ticks: Option<u32>,
        wait_for_combat: Option<u32>,
        expect: Option<String>,
        end_combat: bool,
        target: Option<Ref>,
        target_may_live: bool,
        /// `heal_below` and `heal_with`: the player heals himself.
        heal: Option<Heal>,
        /// `mode`: he attacks with this mode of the weapon in his hand and no
        /// other, or with his bare hands or feet; `None` is the first, as the
        /// engine's own tactician does.
        mode: Option<FightMode>,
    },
    /// Attack a peaceful critter as a player does (the engine's attack
    /// request, the one a click in attack mode makes: combat begins when
    /// the rules allow the attack), then play the fight as [`Action::Fight`]
    /// does until combat ends. Played, not a shortcut. `mode` is the attack
    /// ([`AttackMode`]), kept to through the whole fight;
    /// `expect` and `target_may_live` as for `fight`.
    Attack {
        target: Ref,
        mode: AttackMode,
        max_ticks: Option<u32>,
        wait_for_combat: Option<u32>,
        expect: Option<String>,
        target_may_live: bool,
    },
    /// On the town map: take the entrance labelled `label`.
    TownEntrance {
        label: String,
    },
    /// World map travel to an area and entry into it (through its town
    /// map's entrance `entrance`, or the one labelled `entrance_label`, or
    /// straight onto its map, as the engine enters it), from the map, the
    /// town map or the world map.
    TravelArea {
        area: AreaRef,
        entrance: Option<u32>,
        entrance_label: Option<String>,
    },
    /// With the world map open (a journey that ended beside the city):
    /// click the area's circle, wait for the party to stop, click the
    /// party's marker to enter. Fails when no map of the area loads.
    WorldClick {
        area: AreaRef,
    },
    /// Preconditions. A skill below `value` is raised to it (the engine
    /// lowers none); one at or above is left.
    SetSkill {
        skill: String,
        value: i32,
    },
    /// The probe gives the player this much experience
    /// (`give_exp_points`): levels and hit points come by the engine's
    /// own rules, the skill points stay unspent.
    GiveXp {
        amount: i32,
    },
    GiveItem {
        item: Ref,
        count: u32,
    },
    /// The probe has the player put a carried item on (armour worn,
    /// anything else in the active hand: `wield_obj_critter`), or take it
    /// off (`unwield_slot`), as a script can.
    EquipItem {
        item: Ref,
    },
    UnequipItem {
        item: Ref,
    },
    /// The probe kills the target's placed entry on the current map
    /// (`kill_critter`, as a script does): a stand-in for a fight the layer
    /// cannot stage yet (creatures with no rigged art), a scenario
    /// precondition.
    Kill {
        target: Ref,
    },
    /// The probe cripples limbs of the player (`critter_injure`), as a
    /// critical hit does: a stand-in for a bad fight ([`emit::probe::LIMBS`]
    /// bits).
    Injure {
        limbs: i32,
    },
    SetGlobal {
        global: GlobalRef,
        value: i32,
    },
    SetQuestStage {
        quest: String,
        stage: i32,
        /// Further stages to mark done; no other stage is.
        done: Vec<i32>,
    },
    /// The probe marks a world map area known (`mark_area_known`, as a
    /// `ShowMap` of its marker does): act-boundary state.
    SetAreaKnown {
        area: AreaRef,
    },
    /// Assertions (each a checkpoint, with the assertions next to it).
    AssertQuestStage {
        quest: String,
        stage: i32,
        compare: Compare,
        /// Also the stage's own done bit.
        done: Option<bool>,
    },
    AssertGvar {
        global: GlobalRef,
        value: i32,
        compare: Compare,
        /// Only these bits are compared.
        mask: Option<i32>,
    },
    AssertMap {
        map: String,
    },
    AssertInventoryHas {
        item: Ref,
        count: u32,
    },
    AssertMessageContains {
        text: String,
    },
    AssertZeroRefusals,
    /// The target is on the player's map and elevation and not hidden: a
    /// player sees it and can click it. With `hidden`, the other way round:
    /// it has an object on that map, and none is seen.
    AssertVisible {
        target: Ref,
        hidden: bool,
        /// Seen within so many steps of a hex.
        near: Option<(i32, i32)>,
    },
    /// The area is known on the world map (`mark_area_known`), or not.
    AssertAreaKnown {
        area: AreaRef,
        known: bool,
    },
    /// The game's hour is in `from..to`; `from` above `to` is a range over
    /// midnight.
    AssertHour {
        from: u8,
        to: u8,
    },
    /// The player's crippled limbs are these and no others.
    AssertInjured {
        limbs: i32,
    },
    /// The player wears or holds the item (`critter_inven_obj`: the worn
    /// armour or the active hand), or not.
    AssertEquipped {
        item: Ref,
        equipped: bool,
    },
}

impl Action {
    /// The `do` word of the step.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::Teleport(_) => "teleport",
            Self::Walk(_) => "walk",
            Self::Use(_) => "use",
            Self::Talk(_) => "talk",
            Self::Look(_) => "look",
            Self::Pickup(_) => "pickup",
            Self::Dialogue { .. } => "dialogue",
            Self::Reader { .. } => "reader",
            Self::Close { .. } => "close",
            Self::Key(_) => "key",
            Self::Click { .. } => "click",
            Self::Loot { .. } => "loot",
            Self::Equip { .. } => "equip",
            Self::UseItem { .. } => "use_item",
            Self::Barter { .. } => "barter",
            Self::Skill { kind, .. } => kind,
            Self::GotoMap { .. } => "goto_map",
            Self::Exit { .. } => "exit",
            Self::Fight { .. } => "fight",
            Self::Attack { .. } => "attack",
            Self::TownEntrance { .. } => "town_entrance",
            Self::TravelArea { .. } => "travel_area",
            Self::WorldClick { .. } => "world_click",
            Self::SetSkill { .. } => "set_skill",
            Self::GiveXp { .. } => "give_xp",
            Self::GiveItem { .. } => "give_item",
            Self::EquipItem { .. } => "equip_item",
            Self::UnequipItem { .. } => "unequip_item",
            Self::Kill { .. } => "kill",
            Self::Injure { .. } => "injure",
            Self::SetGlobal { .. } => "set_global",
            Self::SetQuestStage { .. } => "set_quest_stage",
            Self::SetAreaKnown { .. } => "set_area_known",
            Self::AssertQuestStage { .. } => "assert_quest_stage",
            Self::AssertGvar { .. } => "assert_gvar",
            Self::AssertMap { .. } => "assert_map",
            Self::AssertInventoryHas { .. } => "assert_inventory_has",
            Self::AssertMessageContains { .. } => "assert_message_contains",
            Self::AssertZeroRefusals => "assert_zero_refusals",
            Self::AssertVisible { .. } => "assert_visible",
            Self::AssertAreaKnown { .. } => "assert_area_known",
            Self::AssertEquipped { .. } => "assert_equipped",
            Self::AssertHour { .. } => "assert_hour",
            Self::AssertInjured { .. } => "assert_injured",
        }
    }
    /// Whether the step is a shortcut ([`SHORTCUTS`]): setup a player
    /// cannot do.
    pub fn is_shortcut(&self) -> bool {
        is_shortcut(self.kind())
    }

    /// Whether the step is an assertion (read at a checkpoint).
    pub fn is_assertion(&self) -> bool {
        self.kind().starts_with("assert_")
    }
}

/// The results a `fight` step can end with (the engine's `fights` rows).
pub const FIGHT_RESULTS: &[&str] = &["won", "ended", "died", "timeout", "no_combat"];

/// How an `attack` step hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackMode {
    /// No `mode`: it opens with the active hand's primary attack (a punch
    /// with an empty hand), then the engine's tactician fights as it likes.
    Hand,
    /// This mode and no other, from the first attack to the last, with the
    /// hand named (0 left, 1 right) or the active one.
    Only { mode: FightMode, hand: Option<i32> },
}

/// Which mode the player attacks with all through a `fight` or `attack`
/// step: one of the weapon in his hand, or his bare hands or feet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FightMode {
    Primary,
    Secondary,
    Punch,
    Kick,
}

impl FightMode {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "primary" => Self::Primary,
            "secondary" => Self::Secondary,
            "punch" => Self::Punch,
            "kick" => Self::Kick,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Punch => "punch",
            Self::Kick => "kick",
        }
    }
    /// Whether it needs an empty hand.
    pub fn unarmed(self) -> bool {
        matches!(self, Self::Punch | Self::Kick)
    }
}

impl AttackMode {
    /// `primary`, `secondary`, `punch`, `kick`, or a weapon's mode with the
    /// hand before it (`left_primary`, `right_secondary`).
    fn parse(text: &str) -> Option<Self> {
        let (hand, word) = if let Some(word) = text.strip_prefix("left_") {
            (Some(0), word)
        } else if let Some(word) = text.strip_prefix("right_") {
            (Some(1), word)
        } else {
            (None, text)
        };
        let mode = FightMode::parse(word)?;
        (hand.is_none() || !mode.unarmed()).then_some(Self::Only { mode, hand })
    }
}

/// A `fight` step's `expect` where a fight may start or not (a patrol that
/// can be elsewhere): `won`, `ended` or `no_combat`.
pub const FIGHT_ALIVE: &str = "alive";

/// The shortcut `do` words: a debug teleport or map change, story state or
/// a world map area set by the probe, an item given, put on or taken off,
/// a skill raised, a critter killed by script. Each stands in for play;
/// test-story counts them, and a `no_shortcuts` scenario refuses them.
pub const SHORTCUTS: &[&str] = &[
    "teleport",
    "goto_map",
    "set_skill",
    "give_xp",
    "give_item",
    "equip_item",
    "unequip_item",
    "kill",
    "injure",
    "set_global",
    "set_quest_stage",
    "set_area_known",
];

/// Whether `kind` (a `do` word) is a shortcut.
pub fn is_shortcut(kind: &str) -> bool {
    SHORTCUTS.contains(&kind)
}

/// Every `do` word, for the error of an unknown one.
pub const KINDS: &[&str] = &[
    "wait",
    "teleport",
    "walk",
    "use",
    "talk",
    "look",
    "pickup",
    "dialogue",
    "reader",
    "close",
    "key",
    "click",
    "fight",
    "attack",
    "loot",
    "equip",
    "use_item",
    "barter",
    "pick_lock",
    "hack",
    "use_skill",
    "goto_map",
    "exit",
    "town_entrance",
    "travel_area",
    "world_click",
    "set_skill",
    "give_xp",
    "give_item",
    "equip_item",
    "unequip_item",
    "kill",
    "injure",
    "set_global",
    "set_quest_stage",
    "set_area_known",
    "assert_quest_stage",
    "assert_gvar",
    "assert_map",
    "assert_inventory_has",
    "assert_message_contains",
    "assert_zero_refusals",
    "assert_visible",
    "assert_area_known",
    "assert_equipped",
    "assert_hour",
    "assert_injured",
];

/// Fallout 2 skill names to numbers.
pub const SKILLS: [&str; 18] = [
    "small_guns",
    "big_guns",
    "energy_weapons",
    "unarmed",
    "melee_weapons",
    "throwing",
    "first_aid",
    "doctor",
    "sneak",
    "lockpick",
    "steal",
    "traps",
    "science",
    "repair",
    "speech",
    "barter",
    "gambling",
    "outdoorsman",
];

/// The skill number of a name (or of a number written as text).
pub fn skill_number(name: &str) -> Option<u32> {
    let folded = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    if let Ok(n) = folded.parse::<u32>() {
        return (n < 18).then_some(n);
    }
    SKILLS.iter().position(|s| *s == folded).map(|p| p as u32)
}

/// The skills of the engine's skilldex (its rows, Sneak left out: it is a
/// state, not a use on something; and Steal, which opens a screen): what
/// `use_skill` offers.
pub const SKILLDEX: [u32; 6] = [9, 11, 6, 7, 12, 13];
const LOCKPICK: u32 = 9;
const SCIENCE: u32 = 12;
/// How often a skill step tries, by default and at most.
const SKILL_TRIES: u32 = 5;
const MAX_TRIES: i64 = 50;
/// The most kinds of item one `barter` step buys or sells.
const MAX_TRADES: usize = 20;

/// Reads one step's fields, refusing what it does not take.
struct Fields<'a> {
    step: String,
    map: &'a Map<String, Value>,
    used: Vec<&'static str>,
}

impl<'a> Fields<'a> {
    fn err(&self, message: impl std::fmt::Display) -> String {
        format!("step {}: {message}", self.step)
    }
    fn get(&mut self, key: &'static str) -> Option<&'a Value> {
        self.used.push(key);
        self.map.get(key)
    }
    fn string(&mut self, key: &'static str) -> Result<Option<String>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 256 => Ok(Some(s.clone())),
            Some(_) => Err(self.err(format!(
                "`{key}` must be a non-empty text of at most 256 bytes"
            ))),
        }
    }
    fn need_string(&mut self, key: &'static str) -> Result<String, String> {
        self.string(key)?
            .ok_or_else(|| self.err(format!("`{key}` is required")))
    }
    fn int(&mut self, key: &'static str, min: i64, max: i64) -> Result<Option<i64>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => match v.as_i64() {
                Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
                _ => Err(self.err(format!(
                    "`{key}` must be a whole number from {min} to {max}"
                ))),
            },
        }
    }
    fn need_int(&mut self, key: &'static str, min: i64, max: i64) -> Result<i64, String> {
        self.int(key, min, max)?
            .ok_or_else(|| self.err(format!("`{key}` is required")))
    }
    /// `limbs`: a list of the names of [`emit::probe::LIMBS`], as bits.
    fn limbs(&mut self) -> Result<i32, String> {
        let names = emit::probe::LIMBS;
        self.get("limbs")
            .and_then(|v| v.as_array().cloned())
            .and_then(|list| {
                list.iter().try_fold(0, |all, name| {
                    let (bit, _) = names.iter().find(|l| Some(l.1) == name.as_str())?;
                    Some(all | bit)
                })
            })
            .ok_or_else(|| {
                let names = names.map(|l| l.1).join(", ");
                self.err(format!("`limbs` must be a list of these: {names}"))
            })
    }

    fn bool(&mut self, key: &'static str) -> Result<Option<bool>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(self.err(format!("`{key}` must be true or false"))),
        }
    }
    fn compare(&mut self, default: Compare) -> Result<Compare, String> {
        match self.string("compare")? {
            None => Ok(default),
            Some(text) => Compare::parse(&text).ok_or_else(|| {
                self.err(format!(
                    "`compare` is `{text}`; expected eq, ne, ge, gt, le or lt"
                ))
            }),
        }
    }
    fn global(&mut self) -> Result<GlobalRef, String> {
        match self.get("global") {
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(GlobalRef::Name(s.clone())),
            Some(v) if v.as_u64().is_some_and(|n| n < 100_000) => {
                Ok(GlobalRef::Index(v.as_u64().unwrap_or(0) as u32))
            }
            Some(_) => Err(self.err("`global` must be a global's name or index")),
            None => Err(self.err("`global` is required")),
        }
    }
    fn reference(&mut self, key: &'static str) -> Result<Ref, String> {
        let text = self.need_string(key)?;
        check_ref(&text).map_err(|e| self.err(format!("`{key}`: {e}")))?;
        Ok(text)
    }
    /// An item: a form key (an item has no placed reference of its own).
    fn item(&mut self, key: &'static str) -> Result<Ref, String> {
        let text = self.need_string(key)?;
        check_item(&text).map_err(|e| self.err(format!("`{key}`: {e}")))?;
        Ok(text)
    }
    /// A `count`: a whole number from 1, or `"all"`.
    fn count(&mut self, default: Count) -> Result<Count, String> {
        match self.get("count") {
            None => Ok(default),
            Some(v) => count_of(v).map_err(|e| self.err(e)),
        }
    }
    /// A list of `{"item": ..., "count": ...}` (one of each by default).
    fn trades(&mut self, key: &'static str) -> Result<Vec<(Ref, Count)>, String> {
        let list = match self.get(key) {
            None => return Ok(Vec::new()),
            Some(Value::Array(list)) if (1..=MAX_TRADES).contains(&list.len()) => list,
            Some(_) => {
                return Err(self.err(format!(
                    "`{key}` must be a list of 1 to {MAX_TRADES} `{{\"item\": ..., \"count\": ...}}`"
                )));
            }
        };
        let mut out: Vec<(Ref, Count)> = Vec::with_capacity(list.len());
        for (k, entry) in list.iter().enumerate() {
            let at = |e: String| self.err(format!("`{key}` entry {}: {e}", k + 1));
            let Value::Object(entry) = entry else {
                return Err(at("must be an object".to_owned()));
            };
            if let Some(unknown) = entry.keys().find(|k| *k != "item" && *k != "count") {
                return Err(at(format!("unknown key `{unknown}`")));
            }
            let Some(Value::String(item)) = entry.get("item") else {
                return Err(at("`item` (a form key) is required".to_owned()));
            };
            check_item(item).map_err(at)?;
            if out
                .iter()
                .any(|(other, _)| other.eq_ignore_ascii_case(item))
            {
                return Err(at(format!("`{item}` is listed twice")));
            }
            let count = match entry.get("count") {
                None => Some(1),
                Some(v) => count_of(v).map_err(at)?,
            };
            out.push((item.clone(), count));
        }
        Ok(out)
    }
    fn tries(&mut self, default: u32) -> Result<u32, String> {
        Ok(self
            .int("tries", 1, MAX_TRIES)?
            .map_or(default, |n| n as u32))
    }
    fn place(&mut self) -> Result<Option<Place>, String> {
        let near = self.string("near")?;
        let hex = self.int("hex", 0, 39_999)?;
        let elevation = self.int("elevation", 0, 2)?;
        match (near, hex) {
            (Some(_), Some(_)) => Err(self.err("give `near` or `hex`, not both")),
            (Some(r), None) => {
                check_ref(&r).map_err(|e| self.err(format!("`near`: {e}")))?;
                if elevation.is_some() {
                    return Err(self.err("`elevation` goes with `hex`, not `near`"));
                }
                Ok(Some(Place::Near(r)))
            }
            (None, Some(h)) => Ok(Some(Place::Hex {
                hex: h as i32,
                elevation: elevation.map(|e| e as u8),
            })),
            (None, None) if elevation.is_some() => Err(self.err("`elevation` needs `hex`")),
            (None, None) => Ok(None),
        }
    }
    fn area(&mut self) -> Result<AreaRef, String> {
        match self.get("area") {
            Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 256 => {
                Ok(AreaRef::Name(s.trim().to_owned()))
            }
            Some(v) if v.as_u64().is_some_and(|n| n <= u64::from(MAX_AREA)) => {
                Ok(AreaRef::Number(v.as_u64().unwrap_or(0) as u32))
            }
            Some(_) => Err(self.err(format!(
                "`area` must be an area number (0 to {MAX_AREA}) or a name: the area's name in \
                 city.txt, a map marker's editor id or form key"
            ))),
            None => Err(self.err("`area` is required")),
        }
    }
    fn need_place(&mut self) -> Result<Place, String> {
        self.place()?
            .ok_or_else(|| self.err("give `near` (a reference) or `hex`"))
    }
    /// Refuses keys no reader took.
    fn finish(&self) -> Result<(), String> {
        for key in self.map.keys() {
            if !self.used.contains(&key.as_str()) && !["do", "name", "wait"].contains(&key.as_str())
            {
                return Err(self.err(format!("unknown key `{key}`")));
            }
        }
        Ok(())
    }
}

/// A reference's form: `plugin.esm:xxxxxx`, `editor:<id>` or `base:<id>`.
pub fn check_ref(text: &str) -> Result<(), String> {
    if let Some(id) = text
        .strip_prefix("editor:")
        .or_else(|| text.strip_prefix("base:"))
    {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("`{text}`: an editor id is letters, digits and `_`"));
        }
        return Ok(());
    }
    match text.split_once(':') {
        Some((plugin, form))
            if !plugin.is_empty()
                && form.len() == 6
                && form.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "`{text}` is no reference: give `plugin.esm:xxxxxx` (six hex digits), \
             `editor:<EditorId>` or `base:<EditorId>`"
        )),
    }
}

/// An item's form key.
fn check_item(text: &str) -> Result<(), String> {
    if text.starts_with("editor:") || text.starts_with("base:") {
        return Err(format!(
            "`{text}`: an item is named by its form key, `plugin.esm:xxxxxx`"
        ));
    }
    check_ref(text)
}

fn count_of(value: &Value) -> Result<Count, String> {
    match value {
        Value::String(s) if s == "all" => Ok(None),
        v => match v.as_u64() {
            Some(n) if (1..=100_000).contains(&n) => Ok(Some(n as u32)),
            _ => Err("`count` must be a whole number from 1 to 100000, or \"all\"".to_owned()),
        },
    }
}

/// Parses a scenario file's text.
pub fn parse(text: &str) -> Result<Scenario, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let Value::Object(root) = root else {
        return Err("the scenario must be a JSON object".to_owned());
    };
    for key in root.keys() {
        if ![
            "name",
            "description",
            "game",
            "start_map",
            "premade",
            "no_shortcuts",
            "simulated_health",
            "steps",
        ]
        .contains(&key.as_str())
        {
            return Err(format!(
                "unknown top-level key `{key}` (name, description, game, start_map, premade, \
                 no_shortcuts, simulated_health, steps)"
            ));
        }
    }
    let text_of = |key: &str| -> Result<Option<String>, String> {
        match root.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(format!("`{key}` must be a non-empty text")),
        }
    };
    let name = text_of("name")?.ok_or("`name` is required")?;
    let description = text_of("description")?;
    let game = text_of("game")?;
    if let Some(g) = &game
        && g != "fo3"
        && g != "fnv"
    {
        return Err(format!("`game` is `{g}`; expected fo3 or fnv"));
    }
    let start_map = text_of("start_map")?;
    let premade = match root.get("premade") {
        None => 0,
        Some(v) => match v.as_u64() {
            Some(n) if n <= 2 => n as u32,
            _ => return Err("`premade` must be 0, 1 or 2".to_owned()),
        },
    };
    let no_shortcuts = match root.get("no_shortcuts") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`no_shortcuts` must be true or false".to_owned()),
    };
    let simulated_health = match root.get("simulated_health") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`simulated_health` must be true or false".to_owned()),
    };
    if simulated_health && no_shortcuts {
        return Err(
            "`simulated_health` cannot stand with `no_shortcuts`: a played run dies".to_owned(),
        );
    }
    let Some(Value::Array(raw)) = root.get("steps") else {
        return Err("`steps` is required: a list of steps".to_owned());
    };
    if raw.is_empty() {
        return Err("`steps` is empty".to_owned());
    }
    if raw.len() > MAX_STEPS {
        return Err(format!("{} steps; at most {MAX_STEPS}", raw.len()));
    }
    let mut steps = Vec::with_capacity(raw.len());
    for value in raw {
        let (value, times) = repeated_fight(steps.len() + 1, value)?;
        let step = parse_step(steps.len() + 1, &value)?;
        if no_shortcuts && step.action.is_shortcut() {
            return Err(format!(
                "step {}: `{}` is a shortcut, refused in a `no_shortcuts` scenario (shortcuts: {})",
                step.label().trim(),
                step.action.kind(),
                SHORTCUTS.join(", ")
            ));
        }
        for k in 1..=times {
            let mut step = step.clone();
            if let Action::Fight {
                end_combat,
                target_may_live,
                ..
            } = &mut step.action
            {
                *end_combat &= k < times;
                *target_may_live |= k < times;
            }
            if times > 1 {
                step.number = steps.len() + 1;
                step.name = Some(format!("{k}/{times} {}", step.name.unwrap_or_default()));
            }
            steps.push(step);
        }
        if steps.len() > MAX_STEPS {
            return Err(format!("{} steps; at most {MAX_STEPS}", steps.len()));
        }
    }
    Ok(Scenario {
        name,
        description,
        game,
        start_map,
        premade,
        no_shortcuts,
        simulated_health,
        steps,
    })
}

/// The most times one `fight` step repeats.
const MAX_FIGHT_REPEAT: u64 = 50;

/// A `fight` step's `repeat` (1 when it has none) and the step without it:
/// one after another, as many fights, to clear a place whose enemies come
/// in one by one. Only with `expect` [`FIGHT_ALIVE`], since the last of them
/// find nobody.
fn repeated_fight(number: usize, value: &Value) -> Result<(Value, u64), String> {
    let mut value = value.clone();
    let ends = value.get("do").and_then(Value::as_str) == Some("fight")
        && value.get("end_combat").and_then(Value::as_bool) == Some(true);
    if ends && value.get("repeat").and_then(Value::as_u64).unwrap_or(1) < 2 {
        return Err(format!(
            "step {number}: `end_combat` needs `repeat` 2 or more"
        ));
    }
    let Some(repeat) = value
        .as_object_mut()
        .filter(|o| o.get("do").and_then(Value::as_str) == Some("fight"))
        .and_then(|o| o.remove("repeat"))
    else {
        return Ok((value, 1));
    };
    let times = repeat
        .as_u64()
        .filter(|n| (1..=MAX_FIGHT_REPEAT).contains(n))
        .ok_or_else(|| {
            format!("step {number}: `repeat` must be a whole number from 1 to {MAX_FIGHT_REPEAT}")
        })?;
    if value.get("expect").and_then(Value::as_str) != Some(FIGHT_ALIVE) {
        return Err(format!(
            "step {number}: `repeat` needs `expect` `{FIGHT_ALIVE}`"
        ));
    }
    Ok((value, times))
}

fn parse_step(number: usize, value: &Value) -> Result<Step, String> {
    let Value::Object(map) = value else {
        return Err(format!("step {number}: must be a JSON object"));
    };
    let name = match map.get("name") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(format!("step {number}: `name` must be a text")),
    };
    let label = match &name {
        Some(n) => format!("{number} ({n})"),
        None => number.to_string(),
    };
    let kind = match map.get("do") {
        Some(Value::String(s)) => s.clone(),
        _ => {
            return Err(format!(
                "step {label}: `do` is required (one of {})",
                KINDS.join(", ")
            ));
        }
    };
    let wait = match map.get("wait") {
        None => None,
        Some(v) => match v.as_u64() {
            Some(n) if n <= u64::from(MAX_WAIT) => Some(n as u32),
            _ => {
                return Err(format!(
                    "step {label}: `wait` must be a whole number of ticks from 0 to {MAX_WAIT}"
                ));
            }
        },
    };
    let mut f = Fields {
        step: label.clone(),
        map,
        used: Vec::new(),
    };
    let may_stop = kind == "walk" && f.bool("may_stop")?.unwrap_or(false);
    let run = kind == "walk" && f.bool("run")?.unwrap_or(false);
    let or = if kind == "talk" && f.get("or").is_some() {
        Some(f.reference("or")?)
    } else {
        None
    };
    let on_world_map = match f.string("on")? {
        None => false,
        Some(on) if on == "world_map" && ["key", "click"].contains(&kind.as_str()) => true,
        Some(on) => {
            return Err(f.err(format!(
                "`on` is `{on}`; only a `key` or `click` takes it, and only `world_map`"
            )));
        }
    };
    let action = match kind.as_str() {
        "wait" => {
            if wait.is_none() {
                return Err(f.err("`wait` needs its `wait` ticks"));
            }
            Action::Wait
        }
        "teleport" => Action::Teleport(f.need_place()?),
        "walk" => Action::Walk(f.need_place()?),
        "use" => Action::Use(f.reference("target")?),
        "talk" => Action::Talk(f.reference("target")?),
        "look" => Action::Look(f.reference("target")?),
        "pickup" => Action::Pickup(f.reference("target")?),
        "dialogue" => {
            let choice = f.int("choice", 1, 9)?;
            let end = f.bool("end")?.unwrap_or(false);
            let says = f.string("says")?;
            if says.as_ref().is_some_and(|s| s.trim().is_empty() || end) {
                return Err(f.err("`says` gives the words of the option `choice` takes"));
            }
            match (choice, end) {
                (Some(_), true) => return Err(f.err("give `choice` or `end`, not both")),
                (None, false) => return Err(f.err("give `choice` (1 to 9) or `\"end\": true`")),
                (c, _) => Action::Dialogue {
                    choice: c.map(|c| c as u32),
                    says,
                },
            }
        }
        "reader" => {
            let entry = f.int("entry", 1, 9)?.map(|e| e as u32);
            let label = f.string("label")?;
            if entry.is_none() && label.is_none() {
                return Err(f.err("give `entry` (1 to 9), `label`, or both"));
            }
            Action::Reader { entry, label }
        }
        "close" => Action::Close {
            times: f.int("times", 1, 9)?.unwrap_or(1) as u32,
            if_open: f.bool("if_open")?.unwrap_or(false),
        },
        "key" => {
            let key = f.need_string("key")?;
            if !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(f.err(format!(
                    "`key` `{key}` is no key name (such as Escape, Digit1)"
                )));
            }
            Action::Key(key)
        }
        "click" => Action::Click {
            x: f.need_int("x", 0, 639)? as u32,
            y: f.need_int("y", 0, 479)? as u32,
            to: match (f.int("to_x", 0, 639)?, f.int("to_y", 0, 479)?) {
                (Some(x), Some(y)) => Some((x as u32, y as u32)),
                (None, None) => None,
                _ => return Err(f.err("a drag needs both `to_x` and `to_y`".to_owned())),
            },
        },
        "loot" => {
            let target = f.reference("target")?;
            let everything = f.bool("everything")?.unwrap_or(false);
            let named = f.map.contains_key("item") || f.map.contains_key("count");
            let take = match (everything, named) {
                (true, true) => {
                    return Err(f.err("give `item` (with a `count`) or `everything`, not both"));
                }
                (true, false) => Take::Everything,
                (false, true) => Take::Item {
                    item: f.item("item")?,
                    count: f.count(None)?,
                },
                (false, false) => {
                    return Err(f.err("give `item` (a form key) or `\"everything\": true`"));
                }
            };
            let may_be_cut = f.bool("may_be_cut")?.unwrap_or(false);
            Action::Loot {
                target,
                take,
                may_be_cut,
            }
        }
        "equip" => {
            let item = f.item("item")?;
            let slot = match f.string("slot")? {
                None => None,
                Some(text) => Some(Slot::parse(&text).ok_or_else(|| {
                    f.err(format!(
                        "`slot` is `{text}`; expected item1, item2 or armor"
                    ))
                })?),
            };
            Action::Equip { item, slot }
        }
        "use_item" => Action::UseItem {
            item: f.item("item")?,
            from_hand: match f.string("from")?.as_deref() {
                None | Some("inventory") => false,
                Some("hand") => true,
                Some(other) => {
                    return Err(f.err(format!("`from` is `{other}`; expected inventory or hand")));
                }
            },
            only_below: f.int("only_below", 1, 100)?.map(|n| n as u32),
            if_injured: f.bool("if_injured")?.unwrap_or(false),
        },
        "barter" => {
            let (buy, sell) = (f.trades("buy")?, f.trades("sell")?);
            if buy.is_empty() && sell.is_empty() {
                return Err(f.err("give `buy`, `sell` or both"));
            }
            if let Some((item, _)) = buy
                .iter()
                .find(|(b, _)| sell.iter().any(|(s, _)| s.eq_ignore_ascii_case(b)))
            {
                return Err(f.err(format!("`{item}` is both bought and sold")));
            }
            let caps = match f.map.contains_key("caps") {
                true => Some(f.item("caps")?),
                false => None,
            };
            if let Some(caps) = &caps
                && buy
                    .iter()
                    .chain(&sell)
                    .any(|(i, _)| i.eq_ignore_ascii_case(caps))
            {
                return Err(f.err("`caps` settles the price: it is neither bought nor sold"));
            }
            Action::Barter { buy, sell, caps }
        }
        "pick_lock" => Action::Skill {
            kind: "pick_lock",
            skill: LOCKPICK,
            target: Some(f.reference("target")?),
            tries: f.tries(SKILL_TRIES)?,
            until: Until::Unlocked,
        },
        "hack" => Action::Skill {
            kind: "hack",
            skill: SCIENCE,
            target: Some(f.reference("target")?),
            tries: f.tries(SKILL_TRIES)?,
            until: Until::Hacked,
        },
        "use_skill" => {
            let name = f.need_string("skill")?;
            let skill = skill_number(&name)
                .filter(|s| SKILLDEX.contains(s))
                .ok_or_else(|| {
                    f.err(format!(
                        "`skill` `{name}` is none a player uses on something from the skilldex ({})",
                        SKILLDEX
                            .iter()
                            .map(|s| SKILLS[*s as usize])
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
            let target = match f.map.contains_key("target") {
                true => Some(f.reference("target")?),
                false => None,
            };
            let until = if f.map.contains_key("global") {
                Until::Global {
                    global: f.global()?,
                    value: f.need_int("value", i64::from(i32::MIN), i64::from(i32::MAX))? as i32,
                    compare: f.compare(Compare::Eq)?,
                }
            } else if skill == LOCKPICK {
                Until::Unlocked
            } else {
                Until::Used
            };
            if until == Until::Used && f.map.contains_key("tries") {
                return Err(f.err(
                    "`tries` needs something to try for: a `global` with its `value`, or the \
                     lockpick skill on a lock",
                ));
            }
            if until == Until::Unlocked && target.is_none() {
                return Err(f.err("`target` is required: the lock to pick"));
            }
            Action::Skill {
                kind: "use_skill",
                skill,
                target,
                tries: f.tries(if until == Until::Used { 1 } else { SKILL_TRIES })?,
                until,
            }
        }
        "goto_map" => Action::GotoMap {
            map: f.need_string("map")?,
            place: f.place()?,
        },
        "exit" => Action::Exit {
            to: f.need_string("to")?,
            via: match f.string("via")? {
                Some(r) => {
                    check_ref(&r).map_err(|e| f.err(format!("`via`: {e}")))?;
                    Some(r)
                }
                None => None,
            },
            to_elevation: f
                .int("to_elevation", 0, 2)?
                .and_then(|e| u8::try_from(e).ok()),
        },
        "fight" => {
            let heal = match (
                f.int("heal_below", 1, 100)?,
                f.map.contains_key("heal_with"),
            ) {
                (None, false) => None,
                (Some(below), true) => Some(Heal {
                    below: below as u32,
                    with: f.item("heal_with")?,
                }),
                _ => {
                    return Err(f.err(
                        "`heal_below` (percent of the most hit points) and `heal_with` (the \
                         item) go together",
                    ));
                }
            };
            let expect = f.string("expect")?;
            if let Some(e) = &expect
                && e != FIGHT_ALIVE
                && !FIGHT_RESULTS.contains(&e.as_str())
            {
                return Err(f.err(format!(
                    "`expect` `{e}` is none of {FIGHT_ALIVE}, {}",
                    FIGHT_RESULTS.join(", ")
                )));
            }
            let target = match f.map.contains_key("target") {
                true => Some(f.reference("target")?),
                false => None,
            };
            let target_may_live = f.bool("target_may_live")?;
            if target.is_none() && target_may_live.is_some() {
                return Err(f.err("`target_may_live` needs a `target`"));
            }
            let end_combat = f.bool("end_combat")?.unwrap_or(false);
            if end_combat && heal.is_some() {
                return Err(f.err("`end_combat` and `heal_below` do not go together"));
            }
            let mode = match f.string("mode")? {
                None => None,
                Some(m) => Some(FightMode::parse(&m).ok_or_else(|| {
                    f.err(format!(
                        "`mode` `{m}` is none of primary, secondary, punch, kick"
                    ))
                })?),
            };
            if end_combat && mode.is_some() {
                return Err(f.err("`end_combat` and `mode` do not go together"));
            }
            Action::Fight {
                heal,
                mode,
                max_ticks: f.int("max_ticks", 1, 216_000)?.map(|v| v as u32),
                wait_for_combat: f.int("wait_for_combat", 0, 216_000)?.map(|v| v as u32),
                expect,
                end_combat,
                target,
                target_may_live: target_may_live.unwrap_or(false),
            }
        }
        "attack" => {
            let target = f.reference("target")?;
            let mode = match f.string("mode")? {
                None => AttackMode::Hand,
                Some(m) => AttackMode::parse(&m).ok_or_else(|| {
                    f.err(format!(
                        "`mode` `{m}` is none of primary, secondary, punch, kick, \
                         left_primary, left_secondary, right_primary, right_secondary"
                    ))
                })?,
            };
            let expect = f.string("expect")?;
            if let Some(e) = &expect
                && e != FIGHT_ALIVE
                && !FIGHT_RESULTS.contains(&e.as_str())
            {
                return Err(f.err(format!(
                    "`expect` `{e}` is none of {FIGHT_ALIVE}, {}",
                    FIGHT_RESULTS.join(", ")
                )));
            }
            Action::Attack {
                target,
                mode,
                max_ticks: f.int("max_ticks", 1, 216_000)?.map(|v| v as u32),
                wait_for_combat: f.int("wait_for_combat", 0, 216_000)?.map(|v| v as u32),
                expect,
                target_may_live: f.bool("target_may_live")?.unwrap_or(false),
            }
        }
        "town_entrance" => Action::TownEntrance {
            label: f.need_string("label")?,
        },
        "travel_area" => {
            let area = f.area()?;
            let entrance = f.int("entrance", 0, 99)?.map(|e| e as u32);
            let entrance_label = f.string("entrance_label")?;
            if entrance.is_some() && entrance_label.is_some() {
                return Err(f.err("give `entrance` or `entrance_label`, not both"));
            }
            Action::TravelArea {
                area,
                entrance,
                entrance_label,
            }
        }
        "world_click" => Action::WorldClick { area: f.area()? },
        "set_skill" => {
            let skill = f.need_string("skill")?;
            if skill_number(&skill).is_none() {
                return Err(f.err(format!(
                    "`skill` `{skill}` is no Fallout 2 skill ({})",
                    SKILLS.join(", ")
                )));
            }
            Action::SetSkill {
                skill,
                value: f.need_int("value", 0, 300)? as i32,
            }
        }
        "give_xp" => Action::GiveXp {
            amount: f.need_int("amount", 1, 10_000_000)? as i32,
        },
        "give_item" => Action::GiveItem {
            item: f.reference("item")?,
            count: f.int("count", 1, 100_000)?.unwrap_or(1) as u32,
        },
        "equip_item" => Action::EquipItem {
            item: f.reference("item")?,
        },
        "unequip_item" => Action::UnequipItem {
            item: f.reference("item")?,
        },
        "kill" => Action::Kill {
            target: f.reference("target")?,
        },
        "injure" => match f.limbs()? {
            0 => return Err(f.err("`limbs` names no limb to cripple")),
            limbs => Action::Injure { limbs },
        },
        "set_global" => Action::SetGlobal {
            global: f.global()?,
            value: f.need_int("value", i64::from(i32::MIN), i64::from(i32::MAX))? as i32,
        },
        "set_area_known" => Action::SetAreaKnown { area: f.area()? },
        "set_quest_stage" => Action::SetQuestStage {
            quest: f.need_string("quest")?,
            stage: f.need_int("stage", 0, 32_767)? as i32,
            done: match f.get("done") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .and_then(|list| {
                        list.iter()
                            .map(|n| n.as_u64().filter(|n| *n <= 32_767).map(|n| n as i32))
                            .collect()
                    })
                    .ok_or_else(|| f.err("`done` must be a list of stage numbers"))?,
            },
        },
        "assert_quest_stage" => Action::AssertQuestStage {
            quest: f.need_string("quest")?,
            stage: f.need_int("stage", 0, 32_767)? as i32,
            compare: f.compare(Compare::Eq)?,
            done: f.bool("done")?,
        },
        "assert_gvar" => Action::AssertGvar {
            global: f.global()?,
            value: f.need_int("value", i64::from(i32::MIN), i64::from(i32::MAX))? as i32,
            compare: f.compare(Compare::Eq)?,
            mask: f
                .int("mask", i64::from(i32::MIN), i64::from(i32::MAX))?
                .map(|m| m as i32),
        },
        "assert_map" => Action::AssertMap {
            map: f.need_string("map")?,
        },
        "assert_inventory_has" => Action::AssertInventoryHas {
            item: f.reference("item")?,
            count: f.int("count", 1, 100_000)?.unwrap_or(1) as u32,
        },
        "assert_message_contains" => Action::AssertMessageContains {
            text: f.need_string("text")?,
        },
        "assert_zero_refusals" => Action::AssertZeroRefusals,
        "assert_visible" => {
            let near = f.int("hex", 0, 39_999)?;
            let within = f.int("within", 0, 400)?;
            if within.is_some() && near.is_none() {
                return Err(f.err("`within` needs `hex`, which it counts from"));
            }
            let hidden = f.bool("hidden")?.unwrap_or(false);
            if hidden && near.is_some() {
                return Err(f.err("`hex` is for somebody seen, not with `hidden`"));
            }
            Action::AssertVisible {
                target: f.reference("target")?,
                hidden,
                near: near.map(|hex| (hex as i32, within.unwrap_or(0) as i32)),
            }
        }
        "assert_area_known" => Action::AssertAreaKnown {
            area: f.area()?,
            known: f
                .bool("known")?
                .ok_or_else(|| f.err("`known` is required (true or false)"))?,
        },
        "assert_hour" => {
            let from = f.need_int("from", 0, 24)? as u8;
            let to = f.need_int("to", 0, 24)? as u8;
            if from == to {
                return Err(f.err("`from` and `to` are the same: an empty range"));
            }
            Action::AssertHour { from, to }
        }
        "assert_injured" => Action::AssertInjured { limbs: f.limbs()? },
        "assert_equipped" => Action::AssertEquipped {
            item: f.reference("item")?,
            equipped: f.bool("equipped")?.unwrap_or(true),
        },
        other => {
            return Err(format!(
                "step {label}: `do` is `{other}`; expected one of {}",
                KINDS.join(", ")
            ));
        }
    };
    f.finish()?;
    Ok(Step {
        number,
        name,
        wait,
        on_world_map,
        may_stop,
        run,
        or,
        action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn give_xp_is_a_shortcut_a_played_run_refuses() {
        let step = r#"{"do": "give_xp", "amount": 3000}"#;
        let s = parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#)).unwrap();
        assert!(s.steps[0].action.is_shortcut());
        let played = format!(r#"{{"name": "t", "no_shortcuts": true, "steps": [{step}]}}"#);
        assert!(parse(&played).unwrap_err().contains("give_xp"));
        let none = r#"{"name": "t", "steps": [{"do": "give_xp", "amount": 0}]}"#;
        assert!(parse(none).unwrap_err().contains("amount"));
    }

    #[test]
    fn a_no_shortcuts_scenario_refuses_setup_and_others_count_it() {
        let played = r#"{"name": "t", "no_shortcuts": true, "steps": [
            {"do": "talk", "target": "editor:DocMitchellREF"},
            {"do": "dialogue", "choice": 1}
        ]}"#;
        let s = parse(played).expect("a played run parses");
        assert!(s.no_shortcuts);
        assert!(s.steps.iter().all(|st| !st.action.is_shortcut()));
        let err = parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
                {"do": "talk", "target": "editor:DocMitchellREF"},
                {"name": "skip", "do": "set_global", "global": "X", "value": 1}
            ]}"#,
        )
        .expect_err("a shortcut is refused");
        assert!(
            err.contains("2 skip") && err.contains("set_global"),
            "{err}"
        );
        let setup =
            parse(r#"{"name": "t", "steps": [{"do": "set_global", "global": "X", "value": 1}]}"#)
                .expect("shortcuts are allowed by default");
        assert!(!setup.no_shortcuts && setup.steps[0].action.is_shortcut());
        assert!(SHORTCUTS.iter().all(|k| KINDS.contains(k)));
    }

    #[test]
    fn an_answer_may_say_which_words_it_means() {
        let step = |fields: &str| {
            parse(&format!(
                r#"{{"name": "t", "steps": [{{"do": "dialogue", {fields}}}]}}"#
            ))
            .map(|s| s.steps[0].action.clone())
        };
        let meant = |says: Option<&str>| Action::Dialogue {
            choice: Some(2),
            says: says.map(str::to_owned),
        };
        assert_eq!(step(r#""choice": 2"#).unwrap(), meant(None));
        let said = step(r#""choice": 2, "says": "Who are you?""#).unwrap();
        assert_eq!(said, meant(Some("Who are you?")));
        step(r#""choice": 2, "says": " ""#).expect_err("no words");
        step(r#""end": true, "says": "Goodbye.""#).expect_err("an Escape takes no option");
        step(r#""says": "Goodbye.""#).expect_err("no number");
    }

    #[test]
    fn a_talk_may_name_another_who_speaks_first_and_nothing_else_does() {
        let step = |fields: &str| {
            parse(&format!(
                r#"{{"name": "t", "steps": [{{"target": "a.esm:000001", {fields}}}]}}"#
            ))
        };
        let talk = step(r#""do": "talk", "or": "a.esm:000009""#).unwrap();
        assert_eq!(talk.steps[0].or.as_deref(), Some("a.esm:000009"));
        assert_eq!(step(r#""do": "talk""#).unwrap().steps[0].or, None);
        step(r#""do": "talk", "or": "nobody""#).expect_err("not a reference");
        step(r#""do": "use", "or": "a.esm:000009""#).expect_err("only a talk takes it");
    }

    #[test]
    fn a_fight_step_is_played_and_checks_its_expectation() {
        let s = parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
                {"do": "fight"},
                {"do": "fight", "max_ticks": 9000, "wait_for_combat": 600, "expect": "won"}
            ]}"#,
        )
        .expect("fights are play, not shortcuts");
        assert_eq!(
            s.steps[1].action,
            Action::Fight {
                max_ticks: Some(9000),
                wait_for_combat: Some(600),
                expect: Some("won".to_owned()),
                end_combat: false,
                target: None,
                target_may_live: false,
                heal: None,
                mode: None,
            }
        );
        assert!(!s.steps[0].action.is_shortcut() && !s.steps[0].action.is_assertion());
        let err = parse(r#"{"name": "t", "steps": [{"do": "fight", "expect": "fled"}]}"#)
            .expect_err("an unknown result is refused");
        assert!(err.contains("fled") && err.contains("no_combat"), "{err}");
    }

    #[test]
    fn a_fight_may_say_when_and_with_what_he_heals_himself() {
        let step = |fields: &str| {
            parse(&format!(
                r#"{{"name": "t", "no_shortcuts": true, "steps": [{{"do": "fight"{fields}}}]}}"#
            ))
        };
        let s = step(r#", "heal_below": 50, "heal_with": "a.esm:000009""#).expect("play");
        assert!(matches!(
            &s.steps[0].action,
            Action::Fight { heal: Some(h), .. } if h.below == 50 && h.with == "a.esm:000009"
        ));
        step(r#", "heal_below": 50"#).expect_err("with what?");
        step(r#", "heal_with": "a.esm:000009""#).expect_err("when?");
        step(r#", "heal_below": 0, "heal_with": "a.esm:000009""#).expect_err("never");
        let both = r#", "repeat": 2, "expect": "alive", "end_combat": true, "heal_below": 50, "heal_with": "a.esm:000009""#;
        step(both).expect_err("no Enter in a fight he heals in");
    }

    #[test]
    fn a_fight_may_say_which_mode_he_attacks_with() {
        let mode = |fields: &str| {
            let list = format!(r#"{{"name": "t", "steps": [{{"do": "fight"{fields}}}]}}"#);
            parse(&list).map(|s| match &s.steps[0].action {
                Action::Fight { mode, .. } => *mode,
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(mode(""), Ok(None));
        let first = mode(r#", "mode": "primary""#);
        assert_eq!(first, Ok(Some(FightMode::Primary)));
        let second = mode(r#", "mode": "secondary""#);
        assert_eq!(second, Ok(Some(FightMode::Secondary)));
        assert_eq!(mode(r#", "mode": "kick""#), Ok(Some(FightMode::Kick)));
        mode(r#", "mode": "left_primary""#).expect_err("an attack's word");
        mode(r#", "mode": "secondary", "end_combat": true"#).expect_err("played live");
    }

    #[test]
    fn an_attack_step_names_its_target_and_is_play() {
        let s = parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
                {"do": "attack", "target": "falloutnv.esm:123456"},
                {"do": "attack", "target": "editor:DocMitchellREF", "mode": "kick",
                 "max_ticks": 900, "expect": "won"}
            ]}"#,
        )
        .expect("an attack is play, not a shortcut");
        assert_eq!(
            s.steps[0].action,
            Action::Attack {
                target: "falloutnv.esm:123456".to_owned(),
                mode: AttackMode::Hand,
                max_ticks: None,
                wait_for_combat: None,
                expect: None,
                target_may_live: false,
            }
        );
        assert!(matches!(
            &s.steps[1].action,
            Action::Attack {
                mode: AttackMode::Only {
                    mode: FightMode::Kick,
                    hand: None
                },
                max_ticks: Some(900),
                ..
            }
        ));
        assert!(!s.steps[0].action.is_shortcut());
        for (step, part) in [
            (r#"{"do": "attack"}"#, "target"),
            (
                r#"{"do": "attack", "target": "a.esm:000001", "mode": "bite"}"#,
                "secondary",
            ),
            (
                r#"{"do": "attack", "target": "a.esm:000001", "mode": "left_kick"}"#,
                "left_kick",
            ),
            (
                r#"{"do": "attack", "target": "a.esm:000001", "expect": "fled"}"#,
                "no_combat",
            ),
            (
                r#"{"do": "attack", "target": "a.esm:000001", "repeat": 2}"#,
                "repeat",
            ),
        ] {
            let err = parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#)).unwrap_err();
            assert!(err.contains(part), "{err}");
        }
    }

    #[test]
    fn a_fight_step_repeats_to_clear_a_place() {
        let s = parse(
            r#"{"name": "t", "steps": [
                {"do": "fight", "name": "clear", "expect": "alive", "repeat": 3},
                {"do": "wait", "wait": 10}
            ]}"#,
        )
        .unwrap();
        assert_eq!(s.steps.len(), 4);
        assert_eq!(s.steps[2].name.as_deref(), Some("3/3 clear"));
        assert_eq!((s.steps[2].number, s.steps[3].number), (3, 4));
        for (step, part) in [
            (r#"{"do": "fight", "repeat": 3}"#, "alive"),
            (
                r#"{"do": "fight", "expect": "alive", "end_combat": true}"#,
                "repeat",
            ),
            (
                r#"{"do": "fight", "expect": "alive", "repeat": 0}"#,
                "1 to 50",
            ),
            (r#"{"do": "wait", "wait": 5, "repeat": 3}"#, "repeat"),
        ] {
            let err = parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#)).unwrap_err();
            assert!(err.contains(part), "{err}");
        }
    }

    #[test]
    fn the_step_limit_counts_every_repeat() {
        let list = |waits: usize, last: &str| {
            let waits = r#"{"do": "wait", "wait": 1}, "#.repeat(waits);
            parse(&format!(r#"{{"name": "t", "steps": [{waits}{last}]}}"#))
        };
        let wait = r#"{"do": "wait", "wait": 1}"#;
        let fight = r#"{"do": "fight", "expect": "alive", "repeat": 3}"#;
        assert_eq!(list(MAX_STEPS - 1, wait).unwrap().steps.len(), MAX_STEPS);
        assert_eq!(list(MAX_STEPS - 3, fight).unwrap().steps.len(), MAX_STEPS);
        for over in [list(MAX_STEPS, wait), list(MAX_STEPS - 2, fight)] {
            assert_eq!(over.unwrap_err(), "3001 steps; at most 3000");
        }
    }

    #[test]
    fn a_repeated_fight_may_end_combat_but_not_after_the_last() {
        let s = parse(
            r#"{"name": "t", "steps": [
                {"do": "fight", "expect": "alive", "repeat": 3, "end_combat": true}
            ]}"#,
        )
        .unwrap();
        let ends: Vec<bool> = s
            .steps
            .iter()
            .map(|step| matches!(step.action, Action::Fight { end_combat, .. } if end_combat))
            .collect();
        assert_eq!(ends, [true, true, false]);
    }

    #[test]
    fn a_fight_may_name_whom_it_is_for() {
        let s = parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
                {"do": "fight", "target": "a.esm:000001", "expect": "alive", "repeat": 3},
                {"do": "fight", "target": "a.esm:000001", "target_may_live": true},
                {"do": "attack", "target": "a.esm:000001", "target_may_live": true}
            ]}"#,
        )
        .unwrap();
        // Of a repeated fight only the last asks for the target's death.
        let may_live: Vec<bool> = s
            .steps
            .iter()
            .map(|step| match &step.action {
                Action::Fight {
                    target: Some(_),
                    target_may_live,
                    ..
                }
                | Action::Attack {
                    target_may_live, ..
                } => *target_may_live,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(may_live, [true, true, false, true, true]);
        let err = parse(r#"{"name": "t", "steps": [{"do": "fight", "target_may_live": true}]}"#)
            .expect_err("nobody is named");
        assert!(err.contains("needs a `target`"), "{err}");
    }

    #[test]
    fn a_click_may_drag() {
        let s = parse(
            r#"{"name": "t", "steps": [
                {"do": "click", "x": 5, "y": 6, "to_x": 7, "to_y": 8},
                {"do": "click", "x": 5, "y": 6}
            ]}"#,
        )
        .unwrap();
        let to = |i: usize| match s.steps[i].action {
            Action::Click { to, .. } => to,
            _ => panic!("a click"),
        };
        assert_eq!((to(0), to(1)), (Some((7, 8)), None));
        let err = parse(r#"{"name": "t", "steps": [{"do": "click", "x": 5, "y": 6, "to_x": 7}]}"#)
            .unwrap_err();
        assert!(err.contains("to_y"), "{err}");
    }

    #[test]
    fn a_minimal_scenario_parses() {
        let s = parse(
            r#"{"name": "t", "premade": 1, "steps": [
                {"do": "teleport", "near": "fallout3.esm:014bc8"},
                {"do": "use", "target": "editor:MegatonBomb"},
                {"do": "reader", "entry": 2, "label": "Disarm"},
                {"do": "assert_quest_stage", "quest": "MS11", "stage": 20, "compare": "ge"},
                {"do": "set_skill", "skill": "science", "value": 100}
            ]}"#,
        )
        .unwrap();
        assert_eq!(s.premade, 1);
        assert_eq!(s.steps.len(), 5);
        assert!(s.steps[3].action.is_assertion());
        assert_eq!(skill_number("Science"), Some(12));
    }

    #[test]
    fn visibility_travel_and_area_steps_parse() {
        let s = parse(
            r#"{"name": "t", "steps": [
                {"do": "assert_visible", "target": "fallout3.esm:019fc5"},
                {"do": "travel_area", "area": 49, "entrance": 2, "wait": 600},
                {"do": "travel_area", "area": "editor:IgnoredHereButAName"},
                {"do": "assert_area_known", "area": "Town", "known": false}
            ]}"#,
        )
        .unwrap();
        let seen = |keys: &str| {
            let text = format!(
                r#"{{"name": "t", "steps": [{{"do": "assert_visible", "target": "a.esm:000001"{keys}}}]}}"#
            );
            parse(&text).map(|s| s.steps[0].action.clone())
        };
        let wanted = |hidden, near| Action::AssertVisible {
            target: "a.esm:000001".to_owned(),
            hidden,
            near,
        };
        assert_eq!(
            seen(r#", "hex": 20100, "within": 3"#).unwrap(),
            wanted(false, Some((20100, 3)))
        );
        assert_eq!(seen(r#", "hidden": true"#).unwrap(), wanted(true, None));
        assert!(seen(r#", "within": 3"#).is_err(), "from which hex?");
        assert!(seen(r#", "hidden": true, "hex": 20100"#).is_err());
        assert_eq!(
            s.steps[0].action,
            Action::AssertVisible {
                target: "fallout3.esm:019fc5".to_owned(),
                hidden: false,
                near: None,
            }
        );
        assert!(s.steps[0].action.is_assertion());
        assert_eq!(
            s.steps[1].action,
            Action::TravelArea {
                area: AreaRef::Number(49),
                entrance: Some(2),
                entrance_label: None
            }
        );
        assert_eq!(s.steps[1].wait, Some(600));
        assert!(!s.steps[1].action.is_assertion());
        assert_eq!(
            s.steps[2].action,
            Action::TravelArea {
                area: AreaRef::Name("editor:IgnoredHereButAName".to_owned()),
                entrance: None,
                entrance_label: None
            }
        );
        assert_eq!(
            s.steps[3].action,
            Action::AssertAreaKnown {
                area: AreaRef::Name("Town".to_owned()),
                known: false
            }
        );
        assert!(s.steps[3].action.is_assertion());
        for (step, want) in [
            (r#"{"do": "assert_visible"}"#, "`target` is required"),
            (r#"{"do": "assert_visible", "target": "x"}"#, "no reference"),
            (r#"{"do": "travel_area"}"#, "`area` is required"),
            (r#"{"do": "world_click"}"#, "`area` is required"),
            (
                r#"{"do": "click", "x": 1, "y": 2, "on": "town_map"}"#,
                "only `world_map`",
            ),
            (r#"{"do": "wait", "wait": 1, "on": "world_map"}"#, "`on`"),
            (r#"{"do": "travel_area", "area": -1}"#, "area number"),
            (r#"{"do": "travel_area", "area": 1000}"#, "area number"),
            (
                r#"{"do": "travel_area", "area": 1, "entrance": 100}"#,
                "`entrance`",
            ),
            (
                r#"{"do": "travel_area", "area": 1, "entrance": 1, "entrance_label": "Bar"}"#,
                "not both",
            ),
            (
                r#"{"do": "assert_area_known", "area": 1}"#,
                "`known` is required",
            ),
            (
                r#"{"do": "assert_area_known", "area": 1, "known": 1}"#,
                "true or false",
            ),
        ] {
            let error = parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#)).expect_err(step);
            assert!(error.contains(want), "{step}: {error}");
        }
    }

    #[test]
    fn equip_steps_parse() {
        let s = parse(
            r#"{"name": "t", "steps": [
                {"do": "equip_item", "item": "falloutnv.esm:0a472f", "wait": 120},
                {"do": "assert_equipped", "item": "falloutnv.esm:0a472f"},
                {"do": "unequip_item", "name": "off", "item": "editor:Armour"},
                {"do": "assert_equipped", "item": "falloutnv.esm:0a472f", "equipped": false}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            s.steps[0].action,
            Action::EquipItem {
                item: "falloutnv.esm:0a472f".to_owned()
            }
        );
        assert_eq!(s.steps[0].wait, Some(120));
        assert!(!s.steps[0].action.is_assertion());
        assert_eq!(
            s.steps[1].action,
            Action::AssertEquipped {
                item: "falloutnv.esm:0a472f".to_owned(),
                equipped: true
            }
        );
        assert!(s.steps[1].action.is_assertion());
        assert_eq!(s.steps[2].action.kind(), "unequip_item");
        assert!(matches!(
            s.steps[3].action,
            Action::AssertEquipped {
                equipped: false,
                ..
            }
        ));
        for (step, want) in [
            (r#"{"do": "equip_item"}"#, "`item` is required"),
            (r#"{"do": "unequip_item", "item": "x"}"#, "no reference"),
            (
                r#"{"do": "equip_item", "item": "a.esm:000001", "count": 2}"#,
                "unknown key `count`",
            ),
            (
                r#"{"do": "assert_equipped", "item": "a.esm:000001", "equipped": "yes"}"#,
                "true or false",
            ),
        ] {
            let error = parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#)).expect_err(step);
            assert!(error.contains(want), "{step}: {error}");
        }
    }

    #[test]
    fn malformed_scenarios_say_what_is_wrong() {
        let cases = [
            ("[]", "JSON object"),
            (
                r#"{"steps": [{"do": "wait", "wait": 1}]}"#,
                "`name` is required",
            ),
            (r#"{"name": "t", "steps": []}"#, "empty"),
            (
                r#"{"name": "t", "steps": [{"do": "fly"}]}"#,
                "`do` is `fly`",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "use"}]}"#,
                "`target` is required",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "use", "target": "nope"}]}"#,
                "no reference",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "use", "target": "a.esm:00000g"}]}"#,
                "no reference",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "dialogue", "choice": 12}]}"#,
                "from 1 to 9",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "assert_gvar", "global": "G", "value": 1, "colour": 3}]}"#,
                "unknown key `colour`",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "assert_quest_stage", "quest": "Q", "stage": 1, "compare": "about"}]}"#,
                "expected eq",
            ),
            (
                r#"{"name": "t", "bogus": 1, "steps": []}"#,
                "unknown top-level key",
            ),
            (r#"{"name": "t", "premade": 5, "steps": []}"#, "premade"),
            (
                r#"{"name": "t", "steps": [{"do": "teleport", "near": "a.esm:000001", "hex": 4}]}"#,
                "not both",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "set_skill", "skill": "flying", "value": 1}]}"#,
                "no Fallout 2 skill",
            ),
            (
                r#"{"name": "t", "steps": [{"do": "wait"}]}"#,
                "needs its `wait`",
            ),
        ];
        for (text, want) in cases {
            let error = parse(text).expect_err(text);
            assert!(error.contains(want), "{text}: {error}");
        }
    }

    #[test]
    fn the_steps_a_player_has_are_played_not_set_up() {
        let s = parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
                {"do": "loot", "target": "a.esm:000001", "item": "a.esm:000002"},
                {"do": "loot", "target": "a.esm:000001", "item": "a.esm:000002", "count": 3},
                {"do": "loot", "target": "a.esm:000001", "everything": true},
                {"do": "equip", "item": "a.esm:000002"},
                {"do": "equip", "item": "a.esm:000002", "slot": "armor"},
                {"do": "use_item", "item": "a.esm:000002"},
                {"do": "use_item", "item": "a.esm:000002", "from": "hand", "only_below": 60, "if_injured": true},
                {"do": "barter", "buy": [{"item": "a.esm:000002"}],
                 "sell": [{"item": "a.esm:000003", "count": "all"}], "caps": "a.esm:00000f"},
                {"do": "pick_lock", "target": "a.esm:000001"},
                {"do": "hack", "target": "a.esm:000001", "tries": 2},
                {"do": "use_skill", "skill": "first_aid"},
                {"do": "use_skill", "skill": "repair", "target": "a.esm:000001", "tries": 9,
                 "global": "MF_G", "value": 1}
            ]}"#,
        )
        .expect("played steps need no shortcut");
        assert!(s.steps.iter().all(|st| !st.action.is_shortcut()));
        let item = || "a.esm:000002".to_owned();
        let actions: Vec<&Action> = s.steps.iter().map(|st| &st.action).collect();
        let took = |count| Take::Item {
            item: item(),
            count,
        };
        assert!(matches!(actions[0], Action::Loot { take, .. } if *take == took(None)));
        assert!(matches!(actions[1], Action::Loot { take, .. } if *take == took(Some(3))));
        assert!(matches!(
            actions[2],
            Action::Loot {
                take: Take::Everything,
                ..
            }
        ));
        assert!(matches!(actions[3], Action::Equip { slot: None, .. }));
        assert!(matches!(
            actions[4],
            Action::Equip {
                slot: Some(Slot::Armour),
                ..
            }
        ));
        assert!(matches!(
            (actions[5], actions[6]),
            (
                Action::UseItem {
                    from_hand: false,
                    only_below: None,
                    if_injured: false,
                    ..
                },
                Action::UseItem {
                    from_hand: true,
                    only_below: Some(60),
                    if_injured: true,
                    ..
                }
            )
        ));
        assert_eq!(
            *actions[7],
            Action::Barter {
                buy: vec![(item(), Some(1))],
                sell: vec![("a.esm:000003".to_owned(), None)],
                caps: Some("a.esm:00000f".to_owned()),
            }
        );
        let skill = |a: &Action| match a {
            Action::Skill { tries, until, .. } => (*tries, until.clone()),
            other => panic!("{other:?}"),
        };
        assert_eq!(skill(actions[8]), (SKILL_TRIES, Until::Unlocked));
        assert_eq!(skill(actions[9]), (2, Until::Hacked));
        assert_eq!(skill(actions[10]), (1, Until::Used));
        assert!(matches!(
            skill(actions[11]),
            (9, Until::Global { value: 1, .. })
        ));
    }

    #[test]
    fn the_steps_a_player_has_say_what_is_wrong() {
        for (step, want) in [
            (
                r#""do": "loot", "target": "a.esm:000001""#,
                "`item` (a form key)",
            ),
            (
                r#""do": "loot", "target": "a.esm:000001", "everything": true, "count": 2"#,
                "not both",
            ),
            (
                r#""do": "loot", "target": "a.esm:000001", "item": "a.esm:000002", "count": 0"#,
                "from 1 to 100000",
            ),
            (
                r#""do": "equip", "item": "a.esm:000002", "slot": "hat""#,
                "item1, item2 or armor",
            ),
            (
                r#""do": "use_item", "item": "a.esm:000002", "from": "belt""#,
                "inventory or hand",
            ),
            (
                r#""do": "use_item", "item": "a.esm:000002", "only_below": 0"#,
                "from 1 to 100",
            ),
            (r#""do": "barter""#, "`buy`, `sell` or both"),
            (
                r#""do": "barter", "buy": [{"item": "a.esm:000002"}], "sell": [{"item": "a.esm:000002"}]"#,
                "both bought and sold",
            ),
            (
                r#""do": "barter", "buy": [{"item": "a.esm:000002"}], "caps": "a.esm:000002""#,
                "settles the price",
            ),
            (r#""do": "pick_lock""#, "`target`"),
            (
                r#""do": "hack", "target": "a.esm:000001", "tries": 51"#,
                "`tries`",
            ),
            (r#""do": "use_skill", "skill": "barter""#, "skilldex"),
            (
                r#""do": "use_skill", "skill": "lockpick""#,
                "the lock to pick",
            ),
            (
                r#""do": "use_skill", "skill": "first_aid", "tries": 3"#,
                "needs something to try for",
            ),
        ] {
            let text = format!(r#"{{"name": "t", "steps": [{{{step}}}]}}"#);
            let error = parse(&text).expect_err(step);
            assert!(error.contains(want), "{step}: {error}");
        }
    }
    #[test]
    fn simulated_health_is_off_by_default_and_never_in_a_played_run() {
        let text = |more: &str| {
            format!(r#"{{"name": "t", {more}"steps": [{{"do": "wait", "wait": 1}}]}}"#)
        };
        assert!(!parse(&text("")).unwrap().simulated_health);
        assert!(
            parse(&text(r#""simulated_health": true, "#))
                .unwrap()
                .simulated_health
        );
        let both = text(r#""simulated_health": true, "no_shortcuts": true, "#);
        assert!(parse(&both).unwrap_err().contains("no_shortcuts"));
    }
}
