//! The steps that play a screen by what it shows (contracts 13.8): `loot`,
//! `equip`, `use_item`, `barter`, `pick_lock`, `hack` and `use_skill`.
//!
//! The row an item stands on, its number and whether a lock gave way are
//! not known when a scenario is compiled. So these steps are played while
//! the engine runs, as a player does it: look at the screen (a look,
//! `emit::look`), examine the rows of a list until one is the item (the
//! arrow cursor's menu, whose first entry is Look), put the pointer there,
//! look again. What goes to the engine is input
//! records only: keys, pointer moves and buttons, and the autoplay agent's
//! walk-up-and-use actions (`interact`, `use_skill`, `reader_entry`), which
//! run the rules a click runs. Everything sent is in the run's input log,
//! which replays the run without this module.
//!
//! The screens' points are the engine's own rectangles (SPEC-013 3.16 to
//! 3.18, SPEC-014 3.23 and 3.34) on the 640 by 480 surface of a run.

use std::collections::BTreeSet;

use emit::look::{
    CUE_KEY, EXT_USE, EXT_USE_ON, Examined, LEFT_HAND, LOOK_KEY, Look, MERCHANT, MERCHANT_TABLE,
    OBJECTS, PLAYER, PLAYER_TABLE, RIGHT_HAND, TYPE_AMMO, TYPE_ARMOUR, TYPE_DRUG, TYPE_WEAPON,
    WORN, mode,
};
use serde_json::json;

use super::plan::Log;
use super::scenario::{Compare, Count, FightMode, Slot};

pub mod fight;
pub use fight::HUNG;

/// The engine at the other end of a live step.
pub trait Engine {
    /// Hands records to the engine.
    fn send(&mut self, lines: Vec<String>) -> Result<(), String>;
    /// The look of the next look key sent (the keys are answered in order).
    fn look(&mut self) -> Result<Look, String>;
    /// Why the engine refused an agent action of record `since` or later,
    /// if it refused one; what it said of earlier records is dropped.
    fn refusal(&mut self, since: u64) -> Option<String>;
    /// Waits for the engine's answer to the action of record `id`: why it
    /// refused it, or that it did not. `None` when no answer came.
    fn answer(&mut self, id: u64) -> Option<Option<String>>;
}

/// An item, resolved: its form key and PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub pid: u32,
}

impl std::fmt::Display for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}`", self.name)
    }
}

/// A placed object, resolved: its reference and engine id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub id: u32,
}

/// Whom he attacks first, and with which hand (0 left, 1 right; `None` the
/// active one, or the empty one for a punch or a kick).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    pub target: Target,
    pub hand: Option<i32>,
}

/// When a skill step has worked, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Worked {
    Unlocked,
    /// The terminal reader's `unlocked_gvar` is 1; `attempts` is what its
    /// lock allows.
    Hacked {
        unlocked: u32,
        attempts: u32,
    },
    Global {
        name: String,
        index: u32,
        compare: Compare,
        value: i32,
    },
    Used,
}

/// A step to play live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Play {
    Loot {
        target: Target,
        /// `None`: Take All.
        item: Option<(Item, Count)>,
        /// A fight that begins on the way is no fault: nothing is searched.
        may_be_cut: bool,
    },
    /// Esc on the screen in front, so many times; a fault when none is open,
    /// unless that may be so.
    Close {
        times: u32,
        if_open: bool,
    },
    Equip {
        item: Item,
        slot: Option<Slot>,
    },
    UseItem {
        item: Item,
        from_hand: bool,
        /// Only when his hit points are below this percentage of the most.
        only_below: Option<u32>,
        /// Only when a limb of his is crippled.
        if_injured: bool,
    },
    Barter {
        buy: Vec<(Item, Count)>,
        sell: Vec<(Item, Count)>,
        caps: Option<Item>,
    },
    Skill {
        skill: u32,
        /// `None`: the player.
        target: Option<Target>,
        tries: u32,
        worked: Worked,
    },
    /// A fight in which the player heals himself with an item below a
    /// percentage of his most hit points, or keeps to one attack mode.
    Fight {
        heal: Option<(u32, Item)>,
        /// The mode, and the PIDs of the weapons that have only the first.
        mode: Option<(FightMode, BTreeSet<u32>)>,
        /// Whom he attacks to begin it (an `attack` step with a mode).
        opening: Option<Opening>,
        max_ticks: u32,
        wait_for_combat: u32,
    },
    /// Look at the player's active hand and choose the hit mode of the
    /// attack record planned just after (marked [`HAND_MODE`]): the hand's
    /// primary attack, a punch with an empty hand.
    Hand,
}

/// The hit mode a planned `attack` record holds until the hand is read.
pub const HAND_MODE: u8 = 255;
/// The engine's hit modes.
pub const PUNCH_MODE: u8 = 4;
const KICK_MODE: u8 = 5;
const LEFT_PRIMARY: u8 = 0;
const RIGHT_PRIMARY: u8 = 2;

/// The hit mode of a hand: `hand` is the active hand (0 left, 1 right),
/// `held` the PID in it; a punch for an empty hand (SPEC-007 3.6).
pub fn hand_mode(hand: i32, held: Option<u32>, secondary: bool) -> u8 {
    match held {
        None => PUNCH_MODE,
        Some(_) => {
            let base = if hand == 0 {
                LEFT_PRIMARY
            } else {
                RIGHT_PRIMARY
            };
            base + u8::from(secondary)
        }
    }
}

/// `line` (a planned `attack` record) with the hit mode chosen.
pub fn with_hit_mode(line: &str, mode: u8) -> Option<String> {
    let marked = format!("\"hit_mode\":{HAND_MODE}");
    line.contains(&marked)
        .then(|| line.replacen(&marked, &format!("\"hit_mode\":{mode}"), 1))
}

impl Play {
    /// The objects, globals and items the step's looks read.
    pub fn group(&self) -> emit::look::LookGroup {
        let mut group = emit::look::LookGroup::default();
        match self {
            Self::Loot { target, item, .. } => {
                group.objects.push(target.id);
                group.items.extend(item.iter().map(|(i, _)| i.pid));
            }
            Self::Equip { item, .. } | Self::UseItem { item, .. } => {
                group.items.push(item.pid);
            }
            Self::Fight { heal, .. } => {
                group.items.extend(heal.iter().map(|(_, i)| i.pid));
                group.critters = true;
            }
            Self::Barter { buy, sell, caps } => {
                let traded = buy.iter().chain(sell).map(|(i, _)| i.pid);
                group.items.extend(traded.chain(caps.iter().map(|c| c.pid)));
                group.items.sort_unstable();
                group.items.dedup();
            }
            Self::Skill { target, worked, .. } => {
                group.objects.extend(target.iter().map(|t| t.id));
                match worked {
                    Worked::Hacked { unlocked, .. } => group.globals.push(*unlocked),
                    Worked::Global { index, .. } => group.globals.push(*index),
                    Worked::Unlocked | Worked::Used => {}
                }
            }
            Self::Hand | Self::Close { .. } => {}
        }
        group
    }
}

/// Points of the inventory screen.
const SLOT_1: (u32, u32) = (279, 316);
const SLOT_2: (u32, u32) = (370, 316);
const SLOT_ARMOUR: (u32, u32) = (279, 213);
/// The bar's item button.
const ITEM_BUTTON: (u32, u32) = (365, 440);
/// The player's figure once Home has centred the view on it.
const PLAYER_FIGURE: (u32, u32) = (321, 148);
/// The loot screen's Take All button.
const TAKE_ALL: (u32, u32) = (348, 178);
/// The barter screen's Offer button.
const OFFER: (u32, u32) = (48, 459);
/// The move-items counter's ALL button.
const COUNTER_ALL: (u32, u32) = (307, 176);
/// The height of a list row.
const ROW: u32 = 48;

/// A list of a screen: which look list it draws and where.
struct Pane {
    list: u32,
    rows: usize,
    /// The middle of row 0.
    first: (u32, u32),
    up: (u32, u32),
    down: (u32, u32),
    /// Where an item taken from it is dropped.
    drop: (u32, u32),
    /// An equipped item in the list is not to be taken.
    keeps_equipped: bool,
}

const INVENTORY: Pane = Pane {
    list: PLAYER,
    rows: 6,
    first: (156, 59),
    up: (219, 50),
    down: (219, 73),
    drop: SLOT_1,
    keeps_equipped: true,
};
/// The loot screen's target pane, dropped on the player's.
const LOOT: Pane = Pane {
    list: OBJECTS,
    rows: 6,
    first: (409, 59),
    up: (470, 50),
    down: (470, 73),
    drop: (288, 200),
    keeps_equipped: false,
};
/// The barter screen's four columns.
const SELL: Pane = Pane {
    list: PLAYER,
    rows: 3,
    first: (141, 349),
    up: (200, 358),
    down: (200, 384),
    drop: (277, 380),
    keeps_equipped: true,
};
const BUY: Pane = Pane {
    list: MERCHANT,
    rows: 3,
    first: (507, 349),
    up: (433, 358),
    down: (433, 384),
    drop: (362, 380),
    keeps_equipped: false,
};

/// The most the move-items counter moves at once.
const COUNTER_MAX: i32 = 999;
/// Ticks between looks while something is awaited.
const POLL: u32 = 15;
/// Ticks an approach and a use may take, by default.
const APPROACH: u32 = 450;
/// Ticks a step waits for a script to give the interface back.
const INTERFACE: u32 = 1800;
/// Ticks an arrow press is held to open an item's menu (more than 250 ms).
const MENU_HOLD: u32 = 20;
/// The most rows of a list a step examines.
const MAX_ROWS: usize = 400;
/// How often a loot step uses its target: an open container's first use
/// closes it.
const LOOT_USES: u32 = 3;
/// Rounds a barter step gives the caps on the tables.
const CAPS_ROUNDS: u32 = 12;

/// Whether `moved` more packs of ammunition are what `n` packs add to a
/// holder of `had`. The engine counts packs, only the top one part full:
/// two part packs that hold no more than one together become one. No
/// script word reads a loose pack's rounds, so this is the exact count of
/// packs that can be asked for.
fn arrived(n: i32, had: i32, moved: i32) -> bool {
    moved == n || (had > 0 && moved == n - 1)
}

/// The player's hands: the log they write and the engine that answers.
pub struct Hands<'a> {
    pub log: Log,
    engine: &'a mut dyn Engine,
    /// The hit mode the last [`Play::Hand`] chose, until it is used.
    pub hit_mode: Option<u8>,
    /// Escapes sent to close a screen, so far.
    escapes: u32,
    /// What the last [`Play::Fight`] left.
    pub slices: Slices,
}

/// What a fight he heals himself in left for its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slices {
    /// The `command_id`s of its `fight` records, in order.
    pub rows: Vec<u64>,
    /// The player's turns seen.
    pub rounds: u64,
    pub ticks: u32,
    /// How it ended, when a look found it over: `won`, `ended` or
    /// [`fight::THROWN_OUT`].
    pub result: Option<&'static str>,
    /// The enemies seen alive and then dead.
    pub killed: Vec<u64>,
}

type Done = Result<String, String>;
/// How often an action is sent again while the player is busy, and the
/// ticks between.
const BUSY_TRIES: u32 = 20;
const BUSY_WAIT: u32 = 30;
/// What the engine says of an action the player is too busy for.
const BUSY: &str = "the player is busy";

/// Whether a planned line is a click of the player's: an agent action the
/// engine may refuse because an animation still plays.
pub(super) fn clicks(line: &str) -> bool {
    line.contains(r#""kind":"bot""#)
        && [
            "walk",
            "interact",
            "attack",
            "reload",
            "use_item",
            "use_item_on",
            "use_skill",
            "equip",
            "arm_explosive",
        ]
        .iter()
        .any(|op| line.contains(&format!(r#""op":"{op}""#)))
}
/// A point of the screen.
type At = (u32, u32);

impl<'a> Hands<'a> {
    pub fn new(log: Log, engine: &'a mut dyn Engine) -> Self {
        Self {
            log,
            engine,
            hit_mode: None,
            escapes: 0,
            slices: Slices::default(),
        }
    }

    /// Plays one step; what it did, or why it failed. `wait` is the step's
    /// own.
    pub fn play(&mut self, play: &Play, wait: Option<u32>) -> Done {
        self.log.key(CUE_KEY);
        let done = self.play_step(play, wait);
        // No step leaves the game menu open over the map (an Escape on a
        // screen that was already closed opens it): the next key or click
        // would go into the menu.
        let shut = self.shut_menu();
        match (done, shut) {
            (Ok(text), Ok(true)) => Ok(format!("{text}; the game menu it left open was closed")),
            (Ok(text), Ok(false)) => Ok(text),
            (Ok(_), Err(why)) => Err(why),
            (Err(why), _) => Err(why),
        }
    }

    /// Closes the game menu if the game mode shows it open; whether it was.
    fn shut_menu(&mut self) -> Result<bool, String> {
        let mut was = false;
        for _ in 0..3 {
            if self.look()?.mode & mode::MENU == 0 {
                return Ok(was);
            }
            was = true;
            self.log.key("Escape");
            self.log.ticks(POLL);
        }
        if self.look()?.mode & mode::MENU == 0 {
            return Ok(true);
        }
        Err("the game menu stays open over the map".to_owned())
    }

    fn play_step(&mut self, play: &Play, wait: Option<u32>) -> Done {
        match play {
            Play::Loot {
                target,
                item,
                may_be_cut,
            } => self.loot(target, item.as_ref(), *may_be_cut, wait),
            Play::Close { times, if_open } => {
                let done = self.close_front(*times, *if_open);
                self.log.ticks(wait.unwrap_or(30));
                done
            }
            Play::Equip { item, slot } => self.equip(item, *slot, wait),
            Play::UseItem {
                item,
                from_hand,
                only_below,
                if_injured,
            } => {
                let points = match only_below {
                    None => String::new(),
                    Some(limit) => match self.points_below(*limit)? {
                        (text, true) => format!("{text}: "),
                        (text, false) => return Ok(format!("{text}: nothing used")),
                    },
                };
                let limbs = match if_injured {
                    false => None,
                    true => match self.crippled()? {
                        0 => return Ok(format!("{points}crippled: none: nothing used")),
                        limbs => Some(limbs),
                    },
                };
                let done = if *from_hand {
                    self.use_held(item, wait)
                } else {
                    self.use_carried(item, wait)
                };
                let done = done
                    .map(|text| points.clone() + &text)
                    .map_err(|why| points + &why);
                match (done, limbs) {
                    (Ok(text), Some(before)) => Ok(format!(
                        "{text}; crippled before: {}, after: {}",
                        emit::probe::limbs(before),
                        emit::probe::limbs(self.crippled()?)
                    )),
                    (done, _) => done,
                }
            }
            Play::Barter { buy, sell, caps } => self.barter(buy, sell, caps.as_ref(), wait),
            Play::Skill {
                skill,
                target,
                tries,
                worked,
            } => self.skill(*skill, target.as_ref(), *tries, worked, wait),
            Play::Hand => self.hand(),
            Play::Fight {
                heal,
                mode,
                opening,
                max_ticks,
                wait_for_combat,
            } => {
                let done = self.fight(
                    heal.as_ref(),
                    mode.as_ref(),
                    opening.as_ref(),
                    *max_ticks,
                    *wait_for_combat,
                );
                self.log.ticks(wait.unwrap_or(30));
                done
            }
        }
    }

    /// Uses a carried item by its menu in the open inventory.
    fn menu_use(&mut self, look: &Look, item: &Item) -> Result<(), String> {
        let at = self.item_point(look, item)?;
        self.log.point_at(at.0, at.1);
        self.log.button("Right", true);
        self.log.button("Right", false);
        self.log.button("Left", true);
        self.log.ticks(MENU_HOLD);
        // One step down the menu: from Look to Use.
        self.log.point_at(at.0, at.1 + 12);
        self.log.button("Left", false);
        self.log.ticks(5);
        Ok(())
    }

    /// Looks at the active hand and keeps the hit mode it gives. What it
    /// says is `hand;PID or -;mode`, which the attack's row words.
    fn hand(&mut self) -> Done {
        let look = self.look()?;
        let flag = if look.hand == 0 {
            LEFT_HAND
        } else {
            RIGHT_HAND
        };
        let held = look.slots.get(&flag).copied();
        let mode = hand_mode(look.hand, held, false);
        self.hit_mode = Some(mode);
        Ok(format!(
            "{};{};{mode}",
            if look.hand == 0 { "left" } else { "right" },
            held.map_or("-".to_owned(), |p| p.to_string())
        ))
    }

    /// Writes a planned click, waits for the engine's answer and, while
    /// the player is busy, waits and sends it again. The number of the last
    /// record sent, whose answer is the step's. `shift` moves on with the
    /// ticks this adds.
    pub fn planned_click(&mut self, line: &str, shift: &mut u64) -> Result<u64, String> {
        let mut tries = 0;
        loop {
            let id = self.log.planned(line, false, *shift)?;
            // The engine reads on to carry the action out.
            let before = self.log.now();
            self.log.ticks(1);
            *shift += self.log.now() - before;
            self.flush()?;
            match self.engine.answer(id) {
                Some(Some(why)) if why.contains(BUSY) && tries < BUSY_TRIES => {
                    tries += 1;
                    let before = self.log.now();
                    self.log.ticks(BUSY_WAIT);
                    *shift += self.log.now() - before;
                }
                _ => return Ok(id),
            }
        }
    }

    /// Sends what is in the log and not yet sent.
    pub fn flush(&mut self) -> Result<(), String> {
        let lines = self.log.unsent();
        self.engine.send(lines)
    }

    fn look(&mut self) -> Result<Look, String> {
        self.log.key(LOOK_KEY);
        self.log.ticks(1);
        self.flush()?;
        loop {
            match self.engine.look() {
                Err(why) if why == super::engine::SILENT => {
                    self.log.bot(super::plan::alive_query());
                    self.flush()?;
                }
                other => return other,
            }
        }
    }

    /// Looks every [`POLL`] ticks until `seen` or `ticks` have passed; the
    /// last look, and whether it was seen.
    fn until(&mut self, ticks: u32, seen: impl Fn(&Look) -> bool) -> Result<(Look, bool), String> {
        let mut left = ticks;
        loop {
            let step = left.min(POLL);
            self.log.ticks(step);
            left -= step;
            let look = self.look()?;
            if seen(&look) {
                return Ok((look, true));
            }
            if left == 0 {
                return Ok((look, false));
            }
        }
    }

    /// Esc until the screen of `bit` is closed (a counter over it takes the
    /// first).
    fn close(&mut self, bit: i32) -> Result<Look, String> {
        // Already closed: an Escape now would open the game menu.
        let look = self.look()?;
        if look.mode & bit == 0 {
            return Ok(look);
        }
        for _ in 0..4 {
            self.log.key("Escape");
            self.escapes += 1;
            let (look, closed) = self.until(2 * POLL, |l| l.mode & bit == 0)?;
            if closed {
                return Ok(look);
            }
        }
        Err("the screen did not close".to_owned())
    }

    /// Closes the screen of `bit` after `done`, keeping `done`'s own error.
    fn closed(&mut self, bit: i32, done: Done) -> Done {
        let closed = self.close(bit);
        let text = done?;
        closed.map(|_| text)
    }

    /// Waits for the interface: a script (an opening scene) may have
    /// disabled it, and then no key opens a screen.
    fn enabled(&mut self) -> Result<(), String> {
        if self.until(INTERFACE, |l| !l.disabled)?.1 {
            Ok(())
        } else {
            Err("a script holds the interface disabled".to_owned())
        }
    }

    fn open_inventory(&mut self) -> Result<Look, String> {
        self.enabled()?;
        self.log.key("KeyI");
        let (look, open) = self.until(4 * POLL, |l| l.mode & mode::INVENTORY != 0)?;
        if open {
            Ok(look)
        } else {
            Err(format!(
                "the inventory screen did not open ({})",
                screen_words(look.mode)
            ))
        }
    }

    /// Examines the rows of an open list from its top, as the arrow cursor
    /// does (a press held over a row opens its menu, whose first entry is
    /// Look), until `wanted`: the middle of that row, if there is one, and
    /// what was examined. `offset` is the list's scroll position.
    fn examine(
        &mut self,
        pane: &Pane,
        offset: &mut usize,
        wanted: impl Fn(&Examined) -> bool,
    ) -> Result<(Option<At>, Vec<Examined>), String> {
        while *offset > 0 {
            self.log.click(pane.up.0, pane.up.1, None);
            *offset -= 1;
        }
        // The right button changes the hand to the arrow, and back; the
        // screen takes it only with the pointer over it.
        self.log.point_at(pane.first.0, pane.first.1);
        self.log.button("Right", true);
        self.log.button("Right", false);
        let row = |n: usize| (pane.first.0, pane.first.1 + ROW * n as u32);
        let mut seen: Vec<Examined> = Vec::new();
        let mut found = None;
        let mut rows = 0..pane.rows;
        while found.is_none() && seen.len() < MAX_ROWS {
            for n in rows.clone() {
                let at = row(n);
                self.log.point_at(at.0, at.1);
                self.log.button("Left", true);
                self.log.ticks(MENU_HOLD);
                self.log.button("Left", false);
                self.log.key(LOOK_KEY);
                self.log.ticks(1);
            }
            self.flush()?;
            let mut last = None;
            for n in rows {
                last = self.engine.look()?.examined;
                if let Some(item) = last {
                    // At the end of the list the arrow scrolls no more and
                    // the last row is the one seen before.
                    if n + 1 == pane.rows && seen.last().is_some_and(|l| l.object == item.object) {
                        *offset -= 1;
                        last = None;
                        break;
                    }
                    seen.push(item);
                    if found.is_none() && wanted(&item) {
                        found = Some(row(n));
                    }
                }
            }
            if last.is_none() || found.is_some() {
                break;
            }
            self.log.click(pane.down.0, pane.down.1, None);
            *offset += 1;
            rows = pane.rows - 1..pane.rows;
        }
        self.log.button("Right", true);
        self.log.button("Right", false);
        Ok((found, seen))
    }

    /// The row of an open list an item stands on.
    fn find(&mut self, pane: &Pane, offset: &mut usize, item: &Item) -> Result<(u32, u32), String> {
        let (found, seen) = self.examine(pane, offset, |e| {
            e.pid == item.pid && !(pane.keeps_equipped && e.equipped())
        })?;
        found.ok_or_else(|| format!("{item} is not in the list ({})", held(&seen)))
    }

    /// Moves up to `want` of an item out of a list by drags, `offset` the
    /// list's scroll position; how many moved.
    fn take(
        &mut self,
        pane: &Pane,
        offset: &mut usize,
        item: &Item,
        want: Count,
    ) -> Result<i32, String> {
        let free = |look: &Look| {
            let kept = if pane.keeps_equipped {
                look.equipped(item.pid)
            } else {
                0
            };
            look.count(pane.list, item.pid) - kept
        };
        let start = free(&self.look()?);
        if start <= 0 {
            // Say what is there instead.
            return Err(match self.find(pane, offset, item) {
                Ok(_) => format!("{item} is in the list, but not counted"),
                Err(why) => why,
            });
        }
        let want = want.map_or(start, |n| n as i32);
        if start < want {
            return Err(format!("{want} of {item} wanted, the list holds {start}"));
        }
        let mut left = start;
        while start - left < want {
            let row = self.find(pane, offset, item)?;
            self.log.click(row.0, row.1, Some(pane.drop));
            let mut now = free(&self.look()?);
            if now == left {
                // The move-items counter is open over a stack.
                let n = (want - (start - left)).min(COUNTER_MAX);
                for digit in n.to_string().chars() {
                    self.log.key(&format!("Digit{digit}"));
                    self.log.ticks(1);
                }
                self.log.key("Enter");
                self.log.ticks(3);
                now = free(&self.look()?);
            }
            if now == left {
                // The stack is smaller (the item has several entries), so
                // the counter refused: all of it.
                self.log.click(COUNTER_ALL.0, COUNTER_ALL.1, None);
                self.log.key("Enter");
                self.log.ticks(3);
                now = free(&self.look()?);
            }
            if now >= left {
                return Err(format!(
                    "the screen did not move {item} ({} of {want} moved; no room or too heavy)",
                    start - left
                ));
            }
            left = now;
        }
        Ok(start - left)
    }

    /// Esc on the screen in front, `times` times. With none open it would
    /// open the game menu, under which time stands still: nothing is sent,
    /// and the step has not done what it says, unless it says `if_open`.
    fn close_front(&mut self, times: u32, if_open: bool) -> Done {
        let mut sent = 0;
        while sent < times {
            // No mode bit marks a reader; the query plays nothing.
            let query = self.log.bot(super::plan::reader_query());
            let look = self.look()?;
            let screen = look.mode & !(mode::MAP | mode::COMBAT | mode::TURN) != 0;
            if !screen {
                let why = self.engine.answer(query).flatten();
                if why.is_none_or(|why| why.contains("no reader is open")) {
                    break;
                }
            }
            self.log.bot(json!({"op": "close_screen"}));
            self.log.ticks(30);
            sent += 1;
        }
        let text = match (sent, times) {
            (0, _) => "no screen was open: nothing sent".to_owned(),
            (n, all) if n < all => format!("Esc x{n}, then no screen was open"),
            (n, _) => return Ok(format!("Esc x{n}")),
        };
        if if_open {
            Ok(text)
        } else {
            Err(format!(
                "{text} (what was to open it did not; `if_open` where that may be so)"
            ))
        }
    }

    fn loot(
        &mut self,
        target: &Target,
        item: Option<&(Item, Count)>,
        may_be_cut: bool,
        wait: Option<u32>,
    ) -> Done {
        let look = self.look()?;
        let Some(object) = look.objects.get(&target.id).copied() else {
            return Err(format!("`{}` is not on the player's map", target.name));
        };
        if object.kind == 1 && object.state & 3 == 0 {
            return Err(format!(
                "`{}` is alive and awake: a click talks to it, only a body is looted",
                target.name
            ));
        }
        let mut opened = false;
        let mut first = None;
        let cut = |l: &Look| may_be_cut && l.mode & mode::COMBAT != 0;
        let not_searched = || Ok("NOT SEARCHED: a fight began before he had it open".to_owned());
        if cut(&look) {
            return not_searched();
        }
        for _ in 0..LOOT_USES {
            let sent = self
                .log
                .bot(json!({"op": "interact", "target": target.id, "verb": "use"}));
            first.get_or_insert(sent);
            let (look, seen) = self.until(wait.unwrap_or(APPROACH), |l| {
                l.mode & mode::LOOT != 0 || cut(l)
            })?;
            opened = seen && look.mode & mode::LOOT != 0;
            if opened {
                break;
            }
            if cut(&look) {
                return not_searched();
            }
            if !look.objects.contains_key(&target.id) {
                return Err(format!(
                    "the player left the map of `{}` on the way to it (the route crosses an \
                     exit): `walk` or `teleport` near it first",
                    target.name
                ));
            }
        }
        if !opened {
            let why = if object.locked {
                "it is locked".to_owned()
            } else {
                first
                    .and_then(|first| self.engine.refusal(first))
                    .unwrap_or_else(|| "nothing opened".to_owned())
            };
            return Err(format!(
                "the loot screen of `{}` did not open: {why}",
                target.name
            ));
        }
        let done =
            match item {
                Some((item, count)) => {
                    let had = self.look()?.count(PLAYER, item.pid);
                    self.take(&LOOT, &mut 0, item, *count).and_then(|n| {
                    let has = self.look()?.count(PLAYER, item.pid);
                    if has == had + n {
                        Ok(format!("took {n} of {item} ({had} carried before, {has} after)"))
                    } else {
                        Err(format!(
                            "{n} of {item} left the list, but the player had {had} and has {has}"
                        ))
                    }
                })
                }
                None => self.take_all(),
            };
        self.closed(mode::LOOT, done)
            .map_err(|e| format!("`{}`: {e}", target.name))
    }

    fn take_all(&mut self) -> Done {
        let (_, before) = self.examine(&LOOT, &mut 0, |_| false)?;
        if before.is_empty() {
            return Err("it is empty".to_owned());
        }
        self.log.click(TAKE_ALL.0, TAKE_ALL.1, None);
        self.log.ticks(3);
        let (_, after) = self.examine(&LOOT, &mut 0, |_| false)?;
        if !after.is_empty() {
            return Err(format!(
                "Take All left {} of {} entries (the engine refuses what is too heavy to carry)",
                after.len(),
                before.len()
            ));
        }
        Ok(format!(
            "Take All: {} entries taken ({})",
            before.len(),
            pids(&before)
        ))
    }

    fn equip(&mut self, item: &Item, slot: Option<Slot>, wait: Option<u32>) -> Done {
        let look = self.look()?;
        if look.count(PLAYER, item.pid) == 0 {
            return Err(format!("{item} is not carried"));
        }
        let armour = look.kind(item.pid).kind == TYPE_ARMOUR;
        let slot = slot.unwrap_or(match (armour, look.hand) {
            (true, _) => Slot::Armour,
            (false, 0) => Slot::Item1,
            (false, _) => Slot::Item2,
        });
        if slot == Slot::Armour && !armour {
            return Err(format!(
                "{item} is no armour: the armour slot does not take it"
            ));
        }
        let (flag, to) = slot_of(slot);
        if look.in_slot(flag, item.pid) {
            return Ok(format!("{item} is in {} already", slot.name()));
        }
        self.open_inventory()?;
        let done = self.item_point(&look, item).map(|from| {
            self.log.click(from.0, from.1, Some(to));
            self.log.ticks(3);
            String::new()
        });
        self.closed(mode::INVENTORY, done)?;
        self.log.ticks(wait.unwrap_or(30));
        // After the screen closed: the item stays where it was put.
        if self.look()?.in_slot(flag, item.pid) {
            Ok(format!("{item} dragged into {}", slot.name()))
        } else {
            Err(format!(
                "{item} was dragged into {} but is not there",
                slot.name()
            ))
        }
    }

    /// Where the open inventory screen shows a carried item: its list row,
    /// or the slot that holds it when no more of it is carried.
    fn item_point(&mut self, look: &Look, item: &Item) -> Result<(u32, u32), String> {
        if look.count(PLAYER, item.pid) > look.equipped(item.pid) {
            return self.find(&INVENTORY, &mut 0, item);
        }
        [Slot::Item1, Slot::Item2, Slot::Armour]
            .into_iter()
            .map(slot_of)
            .find(|(flag, _)| look.in_slot(*flag, item.pid))
            .map(|(_, point)| point)
            .ok_or_else(|| format!("the inventory screen does not show {item}"))
    }

    /// The player's crippled limbs.
    fn crippled(&mut self) -> Result<i32, String> {
        let vitals = self.look()?.vitals;
        Ok(vitals.ok_or("the look told no injuries")?.limbs)
    }

    /// The player's hit points as a row tells them, and whether they are
    /// below `limit` percent of the most he can have.
    fn points_below(&mut self, limit: u32) -> Result<(String, bool), String> {
        let look = self.look()?;
        let v = look
            .vitals
            .filter(|v| v.most > 0)
            .ok_or("the look told no hit points")?;
        let below = i64::from(v.hit_points) * 100 < i64::from(v.most) * i64::from(limit);
        let word = if below { "below" } else { "not below" };
        let text = format!(
            "hit points {} of {}, {word} {limit} %",
            v.hit_points, v.most
        );
        Ok((text, below))
    }

    fn use_carried(&mut self, item: &Item, wait: Option<u32>) -> Done {
        let look = self.look()?;
        let had = look.count(PLAYER, item.pid);
        if had == 0 {
            return Err(format!("{item} is not carried"));
        }
        let kind = look.kind(item.pid);
        let drug = kind.kind == TYPE_DRUG;
        // The menu is Look, Use, Drop, Cancel for these only: another
        // item's second entry is Unload or Drop.
        if kind.kind == TYPE_WEAPON || !drug && kind.extended & (EXT_USE | EXT_USE_ON) == 0 {
            return Err(format!(
                "the inventory screen's menu of {item} offers no Use{}",
                if kind.kind == TYPE_WEAPON {
                    " (a weapon attacks: `fight`)"
                } else {
                    ""
                }
            ));
        }
        self.open_inventory()?;
        let done = self.menu_use(&look, item).map(|()| String::new());
        let sent = self.escapes;
        self.closed(mode::INVENTORY, done)?;
        // A second Escape: something lay over the inventory, which the use
        // had opened (a note's reader), and the first closed it.
        let reader = self.escapes - sent > 1;
        self.log.ticks(wait.unwrap_or(30));
        let has = self.look()?.count(PLAYER, item.pid);
        let text = used(item, drug, had, has)?;
        Ok(if reader {
            format!("{text}; reader closed (it opened over the inventory and was not read)")
        } else {
            text
        })
    }

    fn use_held(&mut self, item: &Item, wait: Option<u32>) -> Done {
        let look = self.look()?;
        let flag = if look.hand == 0 {
            LEFT_HAND
        } else {
            RIGHT_HAND
        };
        if !look.in_slot(flag, item.pid) {
            return Err(format!(
                "{item} is not in the active hand: `equip` it first"
            ));
        }
        if look.mode & (mode::INVENTORY | mode::LOOT | mode::BARTER | mode::DIALOGUE) != 0 {
            return Err(format!(
                "the bar's item button is covered ({})",
                screen_words(look.mode)
            ));
        }
        let had = look.count(PLAYER, item.pid);
        let kind = look.kind(item.pid);
        if kind.kind == TYPE_WEAPON {
            return Err(format!(
                "{item} is a weapon, whose button attacks: `fight` plays an attack"
            ));
        }
        self.enabled()?;
        self.log.click(ITEM_BUTTON.0, ITEM_BUTTON.1, None);
        if kind.kind == TYPE_DRUG || kind.extended & EXT_USE_ON != 0 {
            // The button gives the use cursor: the click that follows is on
            // the player, whom Home puts in the middle of the view.
            self.log.key("Home");
            self.log.ticks(10);
            self.log.click(PLAYER_FIGURE.0, PLAYER_FIGURE.1, None);
        }
        let drug = kind.kind == TYPE_DRUG;
        let look = if drug {
            // The figure's animation comes first.
            self.until(wait.unwrap_or(APPROACH), |l| {
                l.count(PLAYER, item.pid) < had
            })?
            .0
        } else {
            self.log.ticks(wait.unwrap_or(60));
            self.look()?
        };
        used(item, drug, had, look.count(PLAYER, item.pid))
    }

    fn barter(
        &mut self,
        buy: &[(Item, Count)],
        sell: &[(Item, Count)],
        caps: Option<&Item>,
        wait: Option<u32>,
    ) -> Done {
        let trading = |l: &Look| l.mode & mode::BARTER != 0;
        // An option that opens the screen may have been the last step.
        let (mut look, mut open) = self.until(4 * POLL, trading)?;
        if !open && look.mode & mode::DIALOGUE != 0 {
            // The dialogue's own Barter button.
            self.log.key("KeyB");
            (look, open) = self.until(4 * POLL, trading)?;
        }
        if !open {
            return Err(format!(
                "the barter screen is not open ({}): a dialogue whose option opens it, or whose \
                 person barters, comes first",
                screen_words(look.mode)
            ));
        }
        let before = look;
        let done = self.trade(buy, sell, caps, &before);
        // Esc leaves the barter screen and what is on the tables goes back.
        let after = self.close(mode::BARTER)?;
        self.log.ticks(wait.unwrap_or(30));
        let text = done?;
        // Judged after the screen closed: what the player really has.
        for ((item, count), way) in buy
            .iter()
            .map(|b| (b, 1))
            .chain(sell.iter().map(|s| (s, -1)))
        {
            let (had, has) = (
                before.count(PLAYER, item.pid),
                after.count(PLAYER, item.pid),
            );
            let moved = (has - had) * way;
            let wrong = match count {
                // Packs of ammunition that arrive may join two part
                // packs into one.
                Some(n) if before.kind(item.pid).kind == TYPE_AMMO && way == 1 => {
                    !arrived(*n as i32, had, moved)
                }
                Some(n) => moved != *n as i32,
                None => moved <= 0,
            };
            if wrong {
                return Err(format!(
                    "{text}; but the player had {had} of {item} and has {has}"
                ));
            }
        }
        Ok(match caps {
            Some(caps) => format!(
                "{text}; caps {} before, {} after",
                before.count(PLAYER, caps.pid),
                after.count(PLAYER, caps.pid)
            ),
            None => text,
        })
    }

    /// Fills the tables, evens them out with caps and presses Offer.
    fn trade(
        &mut self,
        buy: &[(Item, Count)],
        sell: &[(Item, Count)],
        caps: Option<&Item>,
        before: &Look,
    ) -> Done {
        let (mut mine, mut theirs) = (0, 0);
        let mut words = Vec::new();
        let mut sold = Vec::new();
        for (item, count) in sell {
            let n = self
                .take(&SELL, &mut mine, item, *count)
                .map_err(|e| format!("to sell: {e}"))?;
            sold.push((item, n));
            words.push(format!("sold {n} of {item}"));
        }
        for (item, count) in buy {
            let n = self
                .take(&BUY, &mut theirs, item, *count)
                .map_err(|e| format!("to buy: {e}"))?;
            words.push(format!("bought {n} of {item}"));
        }
        self.log.ticks(3);
        let (mut price, mut offer) = self.prices()?;
        if let Some(caps) = caps {
            for _ in 0..CAPS_ROUNDS {
                let owed = price - offer;
                if owed <= 0 {
                    break;
                }
                let have = self.look()?.count(PLAYER, caps.pid);
                if have == 0 {
                    break;
                }
                self.take(&SELL, &mut mine, caps, Some(owed.min(have) as u32))?;
                self.log.ticks(3);
                (price, offer) = self.prices()?;
            }
            // Change: the merchant's caps for what the offer is worth more.
            // They may cost more than their number, so a few first.
            let mut each = 8;
            for _ in 0..CAPS_ROUNDS {
                let change = ((offer - price) / each).min(self.look()?.count(MERCHANT, caps.pid));
                if change <= 0 {
                    break;
                }
                self.take(&BUY, &mut theirs, caps, Some(change as u32))?;
                self.log.ticks(3);
                let asked = price;
                (price, offer) = self.prices()?;
                each = (price - asked) / change + 1;
            }
        }
        if price > offer {
            return Err(format!(
                "the merchant asks {price}, the offer is worth {offer}{}",
                match caps {
                    Some(caps) => format!(
                        " with all the player's caps ({} of {caps})",
                        before.count(PLAYER, caps.pid)
                    ),
                    None => " (`caps` names the item that pays the difference)".to_owned(),
                }
            ));
        }
        let filled = self.look()?;
        self.log.click(OFFER.0, OFFER.1, None);
        self.log.ticks(5);
        let look = self.look()?;
        // A trade empties both tables.
        if look
            .counts
            .iter()
            .any(|((list, _), n)| matches!(*list, MERCHANT_TABLE | PLAYER_TABLE) && *n > 0)
        {
            return Err(format!(
                "the merchant refused {offer} for goods priced {price}"
            ));
        }
        // Ammunition on the merchant's side: what was sold arrived there.
        for (item, n) in sold {
            if filled.kind(item.pid).kind != TYPE_AMMO {
                continue;
            }
            let (had, has) = (
                filled.count(MERCHANT, item.pid),
                look.count(MERCHANT, item.pid),
            );
            if !arrived(n, had, has - had) {
                return Err(format!(
                    "sold {n} of {item}, but the merchant had {had} and has {has}"
                ));
            }
        }
        words.push(format!("asked {price}, offered {offer}"));
        Ok(words.join(", "))
    }

    fn prices(&mut self) -> Result<(i32, i32), String> {
        self.look()?
            .price
            .ok_or_else(|| "the barter screen shows no price".to_owned())
    }

    fn skill(
        &mut self,
        skill: u32,
        target: Option<&Target>,
        tries: u32,
        worked: &Worked,
        wait: Option<u32>,
    ) -> Done {
        let look = self.look()?;
        let (id, name) = target.map_or((super::plan::PLAYER, "the player"), |t| {
            (t.id, t.name.as_str())
        });
        if let Some(t) = target
            && !look.objects.contains_key(&t.id)
        {
            return Err(format!("`{name}` is not on the player's map"));
        }
        let done = |look: &Look| match worked {
            Worked::Unlocked => look.objects.get(&id).is_some_and(|o| !o.locked),
            Worked::Hacked { unlocked, .. } => look.globals.get(unlocked) == Some(&1),
            Worked::Global {
                index,
                compare,
                value,
                ..
            } => look
                .globals
                .get(index)
                .is_some_and(|got| compare.holds(i64::from(*got), i64::from(*value))),
            Worked::Used => false,
        };
        let already = done(&look);
        if already && !matches!(worked, Worked::Hacked { .. }) {
            return Err(match worked {
                Worked::Unlocked => format!("`{name}` is not locked: there is nothing to pick"),
                _ => "the global holds already: nothing would show that the skill worked".into(),
            });
        }
        let wait = wait.unwrap_or(APPROACH);
        let using = json!({"op": "use_skill", "skill": skill, "target": id});
        if let Worked::Hacked { attempts, .. } = worked {
            // The skill opens the terminal's lock screen, whose first
            // choice is the attempt.
            let first = self.log.bot(using);
            self.log.ticks(wait);
            if already {
                return Ok(format!("`{name}` is open already"));
            }
            for n in 1..=tries.min(*attempts) {
                self.log.bot(json!({"op": "reader_entry", "index": 0}));
                let (_, open) = self.until(2 * POLL, done)?;
                if open {
                    return Ok(format!("`{name}` hacked at attempt {n}"));
                }
            }
            let why = self.engine.refusal(first);
            return Err(format!(
                "`{name}` did not open in {} attempts{}",
                tries.min(*attempts),
                why.map_or(String::new(), |w| format!(" ({w})"))
            ));
        }
        let mut refused = None;
        for n in 1..=tries {
            let sent = self.log.bot(using.clone());
            if *worked == Worked::Used {
                self.log.ticks(wait);
                let after = self.look()?;
                if let Some(why) = self.engine.refusal(sent) {
                    return Err(format!("the engine refused the use on `{name}`: {why}"));
                }
                // The request alone proves nothing: First Aid and Doctor
                // take time of the world's clock whenever their routine
                // runs (SPEC-013 3.11, 3.12), healthy or not.
                let Some(charge) = clock_charge(skill) else {
                    return Ok(format!("skill {skill} used on `{name}`"));
                };
                let passed = after.time - look.time;
                if passed < charge {
                    let engine = if target.is_none() {
                        "; on oneself the pinned engine does nothing (a known engine fault, \
                         engine-chat-requests.md)"
                    } else {
                        ""
                    };
                    return Err(format!(
                        "skill {skill} on `{name}` did nothing: the clock moved {passed} ticks, \
                         the skill takes {charge} (a dead target and the daily limit take none){engine}"
                    ));
                }
                return Ok(format!(
                    "skill {skill} used on `{name}`: the clock moved {passed} ticks"
                ));
            }
            let (_, open) = self.until(wait, done)?;
            if open {
                return Ok(match worked {
                    Worked::Unlocked => format!("`{name}` unlocked at try {n}"),
                    Worked::Global { name: global, .. } => format!("{global} holds at try {n}"),
                    _ => format!("worked at try {n}"),
                });
            }
            refused = self.engine.refusal(sent).or(refused);
        }
        Err(format!(
            "`{name}`: {} after {tries} tries{}",
            match worked {
                Worked::Unlocked => "still locked".to_owned(),
                Worked::Global { name: global, .. } => format!("{global} does not hold"),
                _ => "nothing".to_owned(),
            },
            refused.map_or(String::new(), |w| format!(" (refused: {w})"))
        ))
    }
}

/// The world clock ticks a use of the skill takes at least, for the two
/// whose use always takes time.
fn clock_charge(skill: u32) -> Option<i64> {
    match skill {
        FIRST_AID => Some(18_000),
        DOCTOR => Some(36_000),
        _ => None,
    }
}
const FIRST_AID: u32 = 6;
const DOCTOR: u32 = 7;

fn slot_of(slot: Slot) -> (i32, (u32, u32)) {
    match slot {
        Slot::Item1 => (LEFT_HAND, SLOT_1),
        Slot::Item2 => (RIGHT_HAND, SLOT_2),
        Slot::Armour => (WORN, SLOT_ARMOUR),
    }
}

/// What a use of an item left: a drug is gone, another item may stay.
fn used(item: &Item, drug: bool, had: i32, has: i32) -> Done {
    if drug && has != had - 1 {
        return Err(format!(
            "{item} was not consumed: {had} carried before, {has} after"
        ));
    }
    let effect = if has == had {
        "; its effect is not judged here: assert it"
    } else {
        ""
    };
    Ok(format!(
        "{item} used ({had} carried before, {has} after{effect})"
    ))
}

/// What a list holds, for a step that did not find its item.
fn held(seen: &[Examined]) -> String {
    if seen.is_empty() {
        "it is empty".to_owned()
    } else {
        format!("it holds {}", pids(seen))
    }
}

/// The PIDs of examined items, a few of them.
fn pids(seen: &[Examined]) -> String {
    let some: Vec<String> = seen.iter().take(12).map(|e| e.pid.to_string()).collect();
    format!(
        "PIDs {}{}",
        some.join(", "),
        if seen.len() > some.len() { ", ..." } else { "" }
    )
}

fn screen_words(bits: i32) -> String {
    let open: Vec<&str> = [
        (mode::INVENTORY, "the inventory"),
        (mode::LOOT, "the loot screen"),
        (mode::BARTER, "the barter screen"),
        (mode::DIALOGUE, "a dialogue"),
        (mode::COMBAT, "combat"),
    ]
    .into_iter()
    .filter(|(bit, _)| bits & bit != 0)
    .map(|(_, word)| word)
    .collect();
    if open.is_empty() {
        "none of these screens is open".to_owned()
    } else {
        format!("open: {}", open.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use emit::look::{Critter, ItemKind, LookObject, Place, Shot, Vitals};
    use serde_json::Value;

    use super::*;

    const CHEST: u32 = 90;
    const CAPS: u32 = 5;
    const KNIFE: u32 = 6;
    const COAT: u32 = 7;
    const PILL: u32 = 8;
    const PISTOL: u32 = 9;
    const ROUNDS: u32 = 77;

    /// One entry of a list.
    #[derive(Debug, Clone)]
    struct Entry {
        object: i64,
        pid: u32,
        count: i32,
        flags: i32,
        /// A weapon's.
        rounds: i32,
    }

    /// The four lists, by look list.
    const LISTS: [u32; 4] = [PLAYER, MERCHANT, MERCHANT_TABLE, PLAYER_TABLE];

    /// Screens that answer the records as the engine's do.
    #[derive(Default)]
    struct Mock {
        lists: [Vec<Entry>; 4],
        /// What the chest holds.
        chest: Vec<Entry>,
        object: LookObject,
        gone: bool,
        mode: i32,
        /// Whether a pill mends his limbs.
        mends: bool,
        disabled_for: u32,
        hand: i32,
        arrow: bool,
        pointer: (u32, u32),
        press: Option<((u32, u32), u64)>,
        now: u64,
        scroll: usize,
        /// The entry the counter is over: its list, place, target list and
        /// the digits typed.
        counter: Option<(u32, usize, u32, String)>,
        examined: Option<Examined>,
        /// The bar's button gave the use cursor.
        using: bool,
        /// Clicks the player is still too busy for.
        busy: u32,
        /// A carried item whose use opens a reader, and whether it is open.
        note: bool,
        reading: bool,
        /// Whoever goes to a body is attacked on the way.
        ambush: bool,
        looks: VecDeque<Look>,
        refusals: VecDeque<(u64, String)>,
        /// The record being taken.
        command: u64,
        /// The world clock, and what a use that works adds to it.
        clock: i64,
        charge: i64,
        global: i32,
        /// Uses of a skill before it works.
        needs: u32,
        uses: u32,
        /// The person has the barter button.
        trades: bool,
        /// Arriving packs of ammunition join a part pack; one gets lost.
        joins: bool,
        lose: bool,
        next: i64,
        sent: Vec<Value>,
        /// Until when the hit point counter rolls and no click counts. Only
        /// in a fight: the steps outside one are not checked for it.
        rolls: u64,
        /// A fight: his points and what each of the enemy's turns costs him.
        points: Vitals,
        blows: VecDeque<i32>,
        /// Where he stands, and who stands around.
        place: Place,
        critters: Vec<Critter>,
        /// What the next attacks are refused with, `""` for not.
        refuse: VecDeque<&'static str>,
        /// What his shots take from their target, 0 a miss.
        deals: VecDeque<i32>,
        shots: Vec<Shot>,
        /// The turn of his in which he stands on another map.
        thrown: Option<i32>,
        /// So many of his shots are rolled and then taken back.
        taken_back: u32,
        /// In this turn he stands a storey higher; whether the others come too.
        climbs: Option<(i32, bool)>,
        /// Turns of his that pass unseen before his second.
        skipped: i32,
    }

    const FIGHTING: i32 = mode::COMBAT | mode::TURN;

    fn near(a: (u32, u32), b: (u32, u32)) -> bool {
        a.0.abs_diff(b.0) < 25 && a.1.abs_diff(b.1) < 13
    }

    impl Mock {
        fn put(&mut self, list: u32, pid: u32, count: i32) {
            self.next += 1;
            let entry = Entry {
                object: self.next,
                pid,
                count,
                flags: 0,
                rounds: 0,
            };
            self.list(list).push(entry);
        }
        fn list(&mut self, list: u32) -> &mut Vec<Entry> {
            if list == OBJECTS {
                &mut self.chest
            } else {
                &mut self.lists[list as usize]
            }
        }
        fn held(&mut self, list: u32, pid: u32) -> i32 {
            self.list(list)
                .iter()
                .filter(|e| e.pid == pid)
                .map(|e| e.count)
                .sum()
        }
        fn panes(&self) -> Vec<(Pane, u32)> {
            match self.mode {
                m if m & mode::INVENTORY != 0 => vec![(INVENTORY, PLAYER)],
                m if m & mode::LOOT != 0 => vec![(LOOT, PLAYER)],
                m if m & mode::BARTER != 0 => {
                    vec![(SELL, PLAYER_TABLE), (BUY, MERCHANT_TABLE)]
                }
                _ => Vec::new(),
            }
        }
        /// The entry under a point: its list, its place and where a drag
        /// takes it.
        fn row(&mut self, at: (u32, u32)) -> Option<(u32, usize, u32, (u32, u32))> {
            for (pane, to) in self.panes() {
                for n in 0..pane.rows {
                    let middle = (pane.first.0, pane.first.1 + ROW * n as u32);
                    // Equipped items stand in their slots, not in the list.
                    let scroll = self.scroll;
                    let shown: Vec<usize> = self
                        .list(pane.list)
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| e.flags == 0)
                        .map(|(k, _)| k)
                        .collect();
                    if near(at, middle) {
                        let place = *shown.get(scroll + n)?;
                        return Some((pane.list, place, to, pane.drop));
                    }
                }
            }
            None
        }
        fn step(&mut self, list: u32, place: usize, to: u32, count: i32) {
            let pid = self.list(list)[place].pid;
            // A part pack that travels joins the one already there.
            let joined = i32::from(pid == ROUNDS && self.held(to, pid) > 0 && self.joins);
            let lost = self.lose && to == PLAYER && pid == ROUNDS;
            let entry = &mut self.list(list)[place];
            entry.count -= count;
            let pid = entry.pid;
            if entry.count == 0 {
                self.list(list).remove(place);
            }
            let count = count - joined - i32::from(lost);
            if let Some(e) = self
                .list(to)
                .iter_mut()
                .find(|e| e.pid == pid && e.flags == 0)
            {
                e.count += count;
            } else {
                self.put(to, pid, count);
            }
        }
        fn release(&mut self, at: (u32, u32)) {
            let Some((from, since)) = self.press.take() else {
                return;
            };
            if let Some((list, place, to, _)) = self.counter.clone() {
                if near(at, COUNTER_ALL) {
                    let all = self.list(list)[place].count;
                    self.counter = Some((list, place, to, all.to_string()));
                }
                return;
            }
            // The arrow's menu opens over a row only; buttons work as ever.
            if self.arrow
                && let Some((list, place, _, _)) = self.row(from)
            {
                // A short press is no menu.
                if self.now - since < 250 {
                    return;
                }
                let entry = self.list(list)[place].clone();
                if at == from {
                    self.examined = Some(Examined {
                        object: entry.object,
                        pid: entry.pid,
                        flags: entry.flags,
                        weapon: matches!(entry.pid, PISTOL | KNIFE),
                        rounds: entry.rounds,
                    });
                } else {
                    self.consume(list, place);
                }
                return;
            }
            if from != at {
                return self.drag(from, at);
            }
            if self.mode & mode::LOOT != 0 && near(at, TAKE_ALL) {
                for e in std::mem::take(&mut self.chest) {
                    self.put(PLAYER, e.pid, e.count);
                }
            }
            for (pane, _) in self.panes() {
                if near(at, pane.up) {
                    self.scroll = self.scroll.saturating_sub(1);
                } else if near(at, pane.down)
                    && self.scroll + pane.rows < self.list(pane.list).len()
                {
                    self.scroll += 1;
                }
            }
            if self.mode & mode::BARTER != 0 && near(at, OFFER) {
                let (price, offer) = self.price();
                if offer >= price {
                    for (list, to) in [(MERCHANT_TABLE, PLAYER), (PLAYER_TABLE, MERCHANT)] {
                        while let Some(e) = self.list(list).first().cloned() {
                            self.step(list, 0, to, e.count);
                        }
                    }
                }
            }
            if self.mode == 0 && near(at, ITEM_BUTTON) {
                self.using = true;
            } else if self.using && near(at, PLAYER_FIGURE) {
                self.using = false;
                let flag = if self.hand == 0 {
                    LEFT_HAND
                } else {
                    RIGHT_HAND
                };
                if let Some(k) = self.lists[0].iter().position(|e| e.flags == flag) {
                    self.consume(PLAYER, k);
                }
            }
        }
        fn consume(&mut self, list: u32, place: usize) {
            if self.note && self.list(list)[place].pid == CAPS {
                self.reading = true;
                return;
            }
            if self.mends {
                self.points.limbs = 0;
            }
            let entry = &mut self.list(list)[place];
            entry.count -= 1;
            let (pid, left) = (entry.pid, entry.count);
            if left == 0 {
                self.list(list).remove(place);
            }
            if pid == PILL {
                self.points.hit_points += 10;
                if self.mode & mode::COMBAT != 0 {
                    // 32 waits of 22 ms.
                    self.rolls = self.now + 704;
                }
            }
        }
        fn drag(&mut self, from: (u32, u32), at: (u32, u32)) {
            let Some((list, place, to, drop)) = self.row(from) else {
                return;
            };
            if self.mode & mode::INVENTORY != 0 {
                let slot = [Slot::Item1, Slot::Item2, Slot::Armour]
                    .into_iter()
                    .map(slot_of)
                    .find(|(_, p)| *p == at);
                if let Some((flag, _)) = slot {
                    for e in &mut self.lists[0] {
                        if e.flags == flag {
                            e.flags = 0;
                        }
                    }
                    self.lists[0][place].flags = flag;
                }
            } else if at == drop {
                if self.list(list)[place].count == 1 {
                    self.step(list, place, to, 1);
                } else {
                    self.counter = Some((list, place, to, String::new()));
                }
            }
        }
        /// Goods are worth 10, a cap 1.
        fn price(&mut self) -> (i32, i32) {
            let worth = |list: &Vec<Entry>| {
                list.iter()
                    .map(|e| e.count * if e.pid == CAPS { 1 } else { 10 })
                    .sum()
            };
            (worth(&self.lists[2]), worth(&self.lists[3]))
        }
        fn key(&mut self, key: &str) {
            if key == LOOK_KEY {
                let look = self.see();
                return self.looks.push_back(look);
            }
            if let Some((list, place, to, digits)) = &mut self.counter {
                if let Some(d) = key.strip_prefix("Digit") {
                    digits.push_str(d);
                } else if key == "Enter" {
                    let n: i32 = digits.parse().unwrap_or(0);
                    let (list, place, to) = (*list, *place, *to);
                    if (1..=self.list(list)[place].count).contains(&n) {
                        self.counter = None;
                        self.step(list, place, to, n);
                    } else if let Some(c) = &mut self.counter {
                        c.3.clear();
                    }
                } else if key == "Escape" {
                    self.counter = None;
                }
                return;
            }
            if key == "Escape" && self.reading {
                self.reading = false;
                return;
            }
            match key {
                "KeyI" if self.disabled_for == 0 && self.mode & !FIGHTING == 0 => {
                    if self.mode & mode::COMBAT != 0 {
                        // It costs 4 action points, or does not open.
                        if self.points.action_points < 4 {
                            return;
                        }
                        self.points.action_points -= 4;
                    }
                    self.mode |= mode::INVENTORY;
                    self.scroll = 0;
                    // A screen opens with the hand.
                    self.arrow = false;
                }
                "KeyB" if self.mode == FIGHTING || self.mode == 0 => self.hand ^= 1,
                "KeyB" if self.mode == mode::DIALOGUE && self.trades => {
                    self.mode |= mode::BARTER;
                    self.scroll = 0;
                }
                "Escape" if self.mode & mode::BARTER != 0 => self.mode = mode::DIALOGUE,
                "Escape" if self.mode == FIGHTING | mode::INVENTORY => {
                    self.mode = FIGHTING | 0x80;
                }
                "Escape" => self.mode &= FIGHTING,
                _ => {}
            }
        }
        fn no(&mut self, why: &str) {
            self.refusals.push_back((self.command, why.to_owned()));
        }
        fn shoot(&mut self, action: &Value) {
            assert!(action.get("location").is_none(), "a plain shot");
            assert_eq!(self.mode & mode::MENU, 0, "a shot under the game menu");
            if let Some(why) = self.refuse.pop_front().filter(|why| !why.is_empty()) {
                return self.no(why);
            }
            if self.points.action_points < 3 {
                return self.no("ActionPoints, at 3 AP");
            }
            let punch = action["hit_mode"].as_u64() >= Some(u64::from(PUNCH_MODE));
            let flag = [LEFT_HAND, RIGHT_HAND][self.hand as usize];
            let gun = self.lists[0].iter_mut().find(|e| e.flags == flag);
            if let (false, Some(gun)) = (punch, gun) {
                if gun.rounds == 0 {
                    return self.no("NoAmmunition, at 3 AP");
                }
                gun.rounds -= if action["hit_mode"] == 3 { 5 } else { 1 };
            }
            self.points.action_points -= 3;
            let taken_back = self.taken_back > 0;
            if taken_back {
                self.taken_back -= 1;
                self.points.action_points += 3;
            }
            let id = action["target"].as_u64().expect("a target") as u32;
            let deal = self.deals.pop_front().unwrap_or(0);
            let foe = self
                .critters
                .iter_mut()
                .find(|c| c.id == id)
                .expect("there");
            foe.hit_points -= if taken_back { 0 } else { deal };
            foe.dead = foe.hit_points <= 0;
            foe.opponent = HE;
            // The first blow opens the fight, and may end it.
            if self.mode == 0 && !foe.dead {
                self.mode = FIGHTING;
            }
            let away = vault_formats::geometry::HexGrid::lattice_distance(self.place.hex, foe.hex);
            self.shots.push(Shot {
                target: id,
                part: 3,
                chance: 60 - 4 * away.expect("on the map"),
                hit: deal > 0,
            });
        }
        /// The others' whole turn; the last one dead, or their blows spent,
        /// the fight is over.
        fn others(&mut self) {
            self.points.hit_points -= self.blows.pop_front().unwrap_or(0);
            if self.blows.is_empty() || self.critters.iter().all(|c| c.dead) {
                self.mode &= !FIGHTING;
                return;
            }
            self.points.action_points = 7;
            self.points.turns += 1 + std::mem::take(&mut self.skipped);
            self.mode |= mode::TURN;
            if self.thrown == Some(self.points.turns) {
                self.place.map += 1;
            }
            if let Some((turn, followed)) = self.climbs
                && turn == self.points.turns
            {
                self.place.elevation += 1;
                if !followed {
                    self.critters.clear();
                }
            }
        }
        fn bot(&mut self, action: &Value) {
            assert!(action["op"] == "fight" || self.mode & mode::MENU == 0);
            match action["op"].as_str() {
                Some("fight") => assert_eq!(action["max_ticks"], 0, "no tactician"),
                Some("end_turn") => {
                    self.points.action_points = 0;
                    self.mode &= !mode::TURN;
                }
                Some("end_combat") => self.mode &= !FIGHTING,
                Some("walk") => {
                    self.place.hex = action["hex"].as_i64().expect("a hex") as i32;
                    self.points.action_points -= 1;
                }
                Some("reload") => {
                    let ammo = self.held(PLAYER, ROUNDS);
                    let id = action["weapon"].as_i64().expect("a weapon");
                    if ammo == 0 {
                        return self.no("no ammunition for it");
                    }
                    let entry = self.lists[0].iter_mut().find(|e| e.object == id);
                    entry.expect("carried").rounds = 5;
                    self.lists[0].retain(|e| e.pid != ROUNDS);
                }
                Some("attack") => self.shoot(action),
                Some("interact") if self.busy > 0 => {
                    self.busy -= 1;
                    self.refusals.push_back((self.command, BUSY.to_owned()));
                }
                Some("interact") if self.gone => {}
                Some("interact") if self.ambush => self.mode = FIGHTING,
                Some("close_screen") => self.key("Escape"),
                Some("reader_entry") if action["index"] == 98 => {
                    self.no(if self.reading {
                        "no number key chooses reader entry 98"
                    } else {
                        "no reader is open"
                    });
                }
                Some("interact") if self.object.locked => {
                    self.refusals.push_back((self.command, "locked".to_owned()));
                }
                Some("interact") => {
                    self.mode = mode::LOOT;
                    self.scroll = 0;
                }
                Some("use_skill") if self.needs == 0 => {
                    self.refusals
                        .push_back((self.command, "the skill request".to_owned()));
                }
                Some("use_skill" | "reader_entry") => {
                    self.uses += 1;
                    self.clock += self.charge;
                    if self.uses >= self.needs {
                        self.object.locked = false;
                        self.global = 1;
                    }
                }
                other => panic!("no player's action: {other:?}"),
            }
        }
        fn see(&mut self) -> Look {
            let mut look = Look {
                mode: self.mode,
                time: self.clock,
                hand: self.hand,
                disabled: self.disabled_for > 0,
                examined: self.examined.take(),
                vitals: Some(self.points),
                place: self.place,
                critters: self.critters.clone(),
                shots: std::mem::take(&mut self.shots),
                ..Look::default()
            };
            if !self.gone {
                look.objects.insert(CHEST, self.object);
            }
            look.globals.insert(700, self.global);
            for pid in [CAPS, KNIFE, COAT, PILL, PISTOL, ROUNDS] {
                let (kind, extended) = match pid {
                    COAT => (TYPE_ARMOUR, 0),
                    PILL => (TYPE_DRUG, 0),
                    ROUNDS => (TYPE_AMMO, 0),
                    PISTOL | KNIFE => (TYPE_WEAPON, 0),
                    CAPS if self.note => (5, EXT_USE),
                    _ => (5, 0),
                };
                look.kinds.insert(pid, ItemKind { kind, extended });
                for list in LISTS.into_iter().chain([OBJECTS]) {
                    look.counts.insert((list, pid), self.held(list, pid));
                }
            }
            for e in &self.lists[0] {
                if e.flags != 0 {
                    look.slots.insert(e.flags, e.pid);
                    look.held.insert(e.flags, (e.object as u32, e.rounds));
                }
            }
            if self.mode & mode::BARTER != 0 {
                look.price = Some(self.price());
            }
            look
        }
    }

    impl Engine for Mock {
        fn send(&mut self, lines: Vec<String>) -> Result<(), String> {
            for line in lines {
                let r: Value = serde_json::from_str(&line).expect("a record");
                let pressed = r["pressed"] == true;
                match r["kind"].as_str().expect("a kind") {
                    "tick" => {
                        self.now = r["now_ms"].as_u64().expect("a time");
                        self.disabled_for = self.disabled_for.saturating_sub(1);
                        if self.mode & FIGHTING == mode::COMBAT {
                            self.others();
                        }
                    }
                    "key" if pressed => self.key(r["physical_key"].as_str().expect("a key")),
                    "key" => {}
                    "pointer_moved" => {
                        let at = |k: &str| r[k].as_f64().expect("a point") as u32;
                        self.pointer = (at("x"), at("y"));
                    }
                    "pointer_button" if self.now < self.rolls => {}
                    "pointer_button" if r["button"] == "Right" => {
                        // The pointer is over a screen's window.
                        if pressed && !self.panes().is_empty() && self.pointer.0 > 0 {
                            self.arrow = !self.arrow;
                        }
                    }
                    "pointer_button" if pressed => self.press = Some((self.pointer, self.now)),
                    "pointer_button" => self.release(self.pointer),
                    "bot" => {
                        self.command = r["command_id"].as_u64().expect("a number");
                        self.bot(&r["action"]);
                    }
                    other => panic!("no player's record: {other}"),
                }
                self.sent.push(r);
            }
            Ok(())
        }
        fn look(&mut self) -> Result<Look, String> {
            self.looks.pop_front().ok_or("no look".to_owned())
        }
        fn answer(&mut self, id: u64) -> Option<Option<String>> {
            let found = self.refusals.iter().find(|(i, _)| *i == id);
            Some(found.map(|(_, why)| why.clone()))
        }
        fn refusal(&mut self, since: u64) -> Option<String> {
            let found = self.refusals.drain(..).rfind(|(id, _)| *id >= since);
            found.map(|(_, why)| why)
        }
    }

    #[test]
    fn an_attack_hits_as_the_active_hand_does() {
        // The hit mode of each hand and mode: a punch for an empty hand.
        assert_eq!(hand_mode(0, Some(KNIFE), false), 0);
        assert_eq!(hand_mode(0, Some(KNIFE), true), 1);
        assert_eq!(hand_mode(1, Some(KNIFE), false), 2);
        assert_eq!(hand_mode(1, Some(KNIFE), true), 3);
        assert_eq!(hand_mode(1, None, true), 4);
        // Read from the screen: the weapon is in the hand of the flag.
        for (hand, flag, wanted) in [(0, LEFT_HAND, 0), (1, RIGHT_HAND, 2), (1, LEFT_HAND, 4)] {
            let mut mock = Mock {
                hand,
                ..Mock::default()
            };
            mock.put(PLAYER, PISTOL, 1);
            mock.lists[PLAYER as usize][0].flags = flag;
            let mut hands = Hands::new(Log::default(), &mut mock);
            let done = hands.play(&Play::Hand, None).unwrap();
            assert_eq!(hands.hit_mode, Some(wanted), "{done}");
            let (side, pid) = (if hand == 0 { "left" } else { "right" }, PISTOL);
            let held = if wanted == 4 {
                "-".to_owned()
            } else {
                pid.to_string()
            };
            assert_eq!(done, format!("{side};{held};{wanted}"));
        }
        // A planned attack record takes the mode once, and only a marked one.
        let line = r#"{"action":{"hit_mode":255,"op":"attack","target":7},"kind":"bot"}"#;
        assert_eq!(
            with_hit_mode(line, 2).unwrap(),
            r#"{"action":{"hit_mode":2,"op":"attack","target":7},"kind":"bot"}"#
        );
        assert!(with_hit_mode(&with_hit_mode(line, 2).unwrap(), 4).is_none());
    }

    #[test]
    fn no_step_leaves_the_game_menu_open_and_no_escape_is_sent_to_a_closed_screen() {
        // A screen already closed gets no Escape: it would open the menu.
        let mut mock = Mock::default();
        let mut hands = Hands::new(Log::default(), &mut mock);
        hands.close(mode::INVENTORY).unwrap();
        hands.flush().unwrap();
        assert!(
            mock.sent.iter().all(|r| r["physical_key"] != "Escape"),
            "{:?}",
            mock.sent
        );
        // The menu a step left open is closed, and the row says so.
        let mut mock = Mock {
            mode: mode::MENU,
            ..Mock::default()
        };
        let done = Hands::new(Log::default(), &mut mock)
            .play(&Play::Hand, None)
            .unwrap();
        assert!(
            done.ends_with("the game menu it left open was closed"),
            "{done}"
        );
        assert_eq!(mock.mode, 0);
    }

    fn item(pid: u32) -> Item {
        Item {
            name: format!("a.esm:{pid:06}"),
            pid,
        }
    }
    fn chest() -> Target {
        Target {
            name: "a.esm:000001".to_owned(),
            id: CHEST,
        }
    }
    fn play(mock: &mut Mock, play: &Play) -> Done {
        let done = Hands::new(Log::default(), mock).play(play, None);
        assert!(mock.looks.is_empty(), "every look asked for was read");
        done
    }
    fn loot(what: Option<(u32, Count)>) -> Play {
        Play::Loot {
            target: chest(),
            item: what.map(|(pid, n)| (item(pid), n)),
            may_be_cut: false,
        }
    }
    fn skill(tries: u32, worked: Worked) -> Play {
        Play::Skill {
            skill: 9,
            target: Some(chest()),
            tries,
            worked,
        }
    }

    #[test]
    fn loot_scrolls_to_its_item_and_takes_a_part_of_the_stack() {
        let mut m = Mock::default();
        for k in 0..8 {
            m.put(OBJECTS, 100 + k, 1);
        }
        m.put(OBJECTS, CAPS, 30);
        let done = play(&mut m, &loot(Some((CAPS, Some(12)))));
        assert!(done.expect("looted").starts_with("took 12 of"));
        assert_eq!((m.held(PLAYER, CAPS), m.held(OBJECTS, CAPS)), (12, 18));
        assert_eq!((m.lists[0].len(), m.mode), (1, 0), "nothing else, closed");
    }

    #[test]
    fn loot_goes_on_over_several_entries_of_an_item() {
        let mut m = Mock::default();
        m.put(OBJECTS, CAPS, 5);
        m.put(OBJECTS, KNIFE, 1);
        m.put(OBJECTS, CAPS, 3);
        play(&mut m, &loot(Some((CAPS, Some(7))))).expect("looted");
        assert_eq!((m.held(PLAYER, CAPS), m.held(OBJECTS, CAPS)), (7, 1));
        play(&mut m, &loot(Some((CAPS, None)))).expect("the last one");
        assert_eq!((m.held(PLAYER, CAPS), m.held(OBJECTS, CAPS)), (8, 0));
    }

    #[test]
    fn loot_says_why_it_took_nothing() {
        let mut m = Mock::default();
        let err = play(&mut m, &loot(None)).expect_err("empty");
        assert!(err.contains("it is empty"), "{err}");
        m.put(OBJECTS, KNIFE, 1);
        let err = play(&mut m, &loot(Some((CAPS, None)))).expect_err("not there");
        assert!(err.contains("not in the list (it holds PIDs 6)"), "{err}");
        m.put(OBJECTS, CAPS, 3);
        let err = play(&mut m, &loot(Some((CAPS, Some(4))))).expect_err("too few");
        assert!(err.contains("the list holds 3"), "{err}");
        assert_eq!(m.mode, 0, "a failed step closes its screen");
        m.object.locked = true;
        let err = play(&mut m, &loot(None)).expect_err("locked");
        assert!(err.contains("it is locked"), "{err}");
        // A person: awake, then dead.
        m.object = LookObject {
            kind: 1,
            ..LookObject::default()
        };
        let err = play(&mut m, &loot(None)).expect_err("awake");
        assert!(err.contains("only a body"), "{err}");
        m.object.state = 1;
        play(&mut m, &loot(None)).expect("a body");
        assert!(m.chest.is_empty());
        m.gone = true;
        let err = play(&mut m, &loot(None)).expect_err("gone");
        assert!(err.contains("not on the player's map"), "{err}");
    }

    #[test]
    fn a_search_cut_short_is_said_and_a_close_without_a_screen_sends_nothing() {
        let search = |may_be_cut| Play::Loot {
            target: chest(),
            item: None,
            may_be_cut,
        };
        let mut m = Mock {
            ambush: true,
            ..Mock::default()
        };
        m.put(OBJECTS, KNIFE, 1);
        let done = play(&mut m, &search(true)).expect("said, no fault");
        assert!(done.starts_with("NOT SEARCHED"), "{done}");
        let uses = m.sent.iter().filter(|r| r["kind"] == "bot").count();
        assert_eq!((uses, m.chest.len()), (1, 1));
        // The `close` after it: over the fight no screen is open, which only
        // a step that says so may find.
        let close = |times, if_open| Play::Close { times, if_open };
        let done = play(&mut m, &close(1, true)).expect("nothing");
        assert_eq!(done, "no screen was open: nothing sent");
        let why = play(&mut m, &close(1, false)).expect_err("nothing was closed");
        assert!(why.starts_with("no screen was open: nothing sent"), "{why}");
        assert_eq!(m.mode, FIGHTING);
        // Already in a fight, he does not go.
        assert!(
            play(&mut m, &search(true)).is_ok_and(|d| d.starts_with("NOT SEARCHED")),
            "in a fight"
        );
        m.mode = 0;
        play(&mut m, &search(false)).expect_err("a fault without the word");
        // A screen, a reader without a mode bit, and more Escapes than
        // screens.
        for (mode, reading, times, says) in [
            (mode::LOOT, false, 1, "Esc x1"),
            (0, true, 1, "Esc x1"),
            (mode::DIALOGUE, false, 2, "Esc x1, then no screen was open"),
        ] {
            let mut m = Mock {
                mode,
                reading,
                ..Mock::default()
            };
            let done = play(&mut m, &close(times, true)).expect("closed");
            assert_eq!((done.as_str(), m.mode, m.reading), (says, 0, false));
            // One screen of two is not two.
            let mut m = Mock {
                mode,
                reading,
                ..Mock::default()
            };
            assert_eq!(play(&mut m, &close(times, false)).is_ok(), times == 1);
        }
    }

    #[test]
    fn equip_puts_an_item_in_its_slot_once_the_interface_is_back() {
        let mut m = Mock {
            hand: 1,
            disabled_for: 900,
            ..Mock::default()
        };
        m.put(PLAYER, CAPS, 9);
        m.put(PLAYER, KNIFE, 1);
        m.put(PLAYER, COAT, 1);
        let equip = |pid, slot| Play::Equip {
            item: item(pid),
            slot,
        };
        play(&mut m, &equip(KNIFE, None)).expect("the active hand");
        play(&mut m, &equip(COAT, None)).expect("the armour slot");
        let look = m.see();
        assert!(look.in_slot(RIGHT_HAND, KNIFE) && look.in_slot(WORN, COAT));
        assert_eq!(m.mode, 0);
        let done = play(&mut m, &equip(KNIFE, Some(Slot::Item2))).expect("held");
        assert!(done.contains("already"), "{done}");
        let err = play(&mut m, &equip(CAPS, Some(Slot::Armour))).expect_err("no armour");
        assert!(err.contains("no armour"), "{err}");
        let err = play(&mut m, &equip(PILL, None)).expect_err("none");
        assert!(err.contains("not carried"), "{err}");
        m.disabled_for = 10 * INTERFACE;
        let err = play(&mut m, &equip(CAPS, None)).expect_err("a scene");
        assert!(err.contains("interface disabled"), "{err}");
    }

    #[test]
    fn use_item_consumes_a_drug_from_the_menu_and_from_the_hand() {
        let mut m = Mock::default();
        m.put(PLAYER, PISTOL, 1);
        m.put(PLAYER, PILL, 3);
        let using = |pid, from_hand| Play::UseItem {
            item: item(pid),
            from_hand,
            only_below: None,
            if_injured: false,
        };
        play(&mut m, &using(PILL, false)).expect("swallowed");
        assert_eq!((m.held(PLAYER, PILL), m.mode), (2, 0));
        let err = play(&mut m, &using(PILL, true)).expect_err("not held");
        assert!(err.contains("`equip` it first"), "{err}");
        let hold = Play::Equip {
            item: item(PILL),
            slot: None,
        };
        play(&mut m, &hold).expect("held");
        play(&mut m, &using(PILL, true)).expect("swallowed");
        assert_eq!(m.held(PLAYER, PILL), 1);
        // What stays carried shows no effect, and the row says so.
        let kept = used(&item(CAPS), false, 2, 2).expect("sent");
        assert!(kept.contains("not judged"), "{kept}");
        let err = play(&mut m, &using(PISTOL, false)).expect_err("a weapon");
        assert!(err.contains("`fight`"), "{err}");
        let err = play(&mut m, &using(COAT, false)).expect_err("none");
        assert!(err.contains("not carried"), "{err}");
    }

    const HE: u32 = 18_000;

    /// A fight at hex 20100 with a loaded pistol in his right hand and one
    /// enemy five hexes off.
    fn battle(blows: &[i32], pills: i32) -> Mock {
        let mut m = Mock {
            mode: FIGHTING,
            hand: 1,
            points: Vitals {
                hit_points: 41,
                most: 41,
                action_points: 7,
                turns: 4,
                ..Vitals::default()
            },
            place: Place {
                map: 3,
                hex: 20_100,
                id: HE,
                ..Place::default()
            },
            critters: vec![foe(70, 20_105)],
            blows: blows.iter().copied().collect(),
            ..Mock::default()
        };
        m.put(PLAYER, CAPS, 9);
        m.put(PLAYER, PISTOL, 1);
        m.lists[0][1].flags = RIGHT_HAND;
        m.lists[0][1].rounds = 99;
        if pills > 0 {
            m.put(PLAYER, PILL, pills);
        }
        m
    }
    fn foe(id: u32, hex: i32) -> Critter {
        Critter {
            id,
            hex,
            hit_points: 10,
            team: 44,
            opponent: HE,
            ..Critter::default()
        }
    }
    fn fight(wait_for_combat: u32) -> Play {
        Play::Fight {
            heal: Some((50, item(PILL))),
            mode: None,
            opening: None,
            max_ticks: 6000,
            wait_for_combat,
        }
    }
    /// Plays the fight: its text and what it left.
    fn fought(m: &mut Mock) -> (String, Slices) {
        let mut hands = Hands::new(Log::default(), m);
        let text = hands.play(&fight(0), None).expect("fought");
        (text, std::mem::take(&mut hands.slices))
    }
    /// What he did, of `op`: each record's `field`.
    fn sent(m: &Mock, op: &str, field: &str) -> Vec<u64> {
        m.sent
            .iter()
            .filter(|r| r["kind"] == "bot" && r["action"]["op"] == op)
            .map(|r| r["action"][field].as_u64().expect("a number"))
            .collect()
    }

    #[test]
    fn a_player_heals_himself_in_his_turn_below_the_mark_and_not_above_it() {
        // 41, then 11 of 41: he needs one; 21 is above half.
        let mut m = battle(&[30, 5, 1], 3);
        let (text, slices) = fought(&mut m);
        assert_eq!((slices.result, slices.rounds), (Some("ended"), 3));
        assert!(
            text.starts_with("2 of ")
                && text.contains("turn 2: 1, HP 11 to 21, AP 7 to 3")
                && text.contains("turn 3: 1, HP 16 to 26, AP 7 to 3")
                && text.ends_with("his turns: 41, 11, 16"),
            "{text}"
        );
        assert_eq!((m.held(PLAYER, PILL), m.mode), (1, 0));
        // No debug record, and no agent action on the item.
        let odd = |r: &&Value| r["kind"] == "debug" || r["action"]["op"] == "use_item";
        assert_eq!(m.sent.iter().find(odd), None);
        // Two in one opening when one is not enough.
        let mut m = battle(&[39, 1], 3);
        let (text, _) = fought(&mut m);
        assert!(text.contains("turn 2: 2, HP 2 to 22, AP 7 to 3"), "{text}");
        // Three from the first row, each look down the list only after the
        // counter stands: a click made while it rolls is lost.
        let mut m = battle(&[39, 1], 4);
        m.lists[0].rotate_right(1);
        (m.points.hit_points, m.points.most) = (40, 60);
        let (text, _) = fought(&mut m);
        assert!(text.contains("turn 2: 3, HP 1 to 31, AP 7 to 3"), "{text}");
        // Above the mark, or with nothing to use, he opens nothing.
        for (blows, pills) in [(&[10, 5][..], 3), (&[30, 5][..], 0)] {
            let mut m = battle(blows, pills);
            let (text, _) = fought(&mut m);
            assert!(text.starts_with("0 of "), "{text}");
            assert!(!m.sent.iter().any(|r| r["physical_key"] == "KeyI"));
        }
        // The game menu left open over the fight is closed first.
        let mut m = battle(&[1], 0);
        m.mode |= mode::MENU;
        let (text, slices) = fought(&mut m);
        assert!(
            text.contains("; game menu found open and closed 1;"),
            "{text}"
        );
        assert_eq!((slices.result, m.mode), (Some("ended"), 0));
        // No combat: the engine's own word is asked for, once.
        let mut m = battle(&[], 1);
        m.mode = 0;
        let mut hands = Hands::new(Log::default(), &mut m);
        hands.play(&fight(4), None).expect("waited");
        assert_eq!((hands.slices.result, hands.slices.rounds), (None, 0));
        assert_eq!(hands.slices.rows.len(), 1);
    }

    #[test]
    fn he_keeps_to_the_mode_asked_for_and_the_row_names_it() {
        let play = |m: &mut Mock, mode| {
            let fight = Play::Fight {
                heal: None,
                mode: Some((mode, [KNIFE].into())),
                opening: None,
                max_ticks: 6000,
                wait_for_combat: 0,
            };
            let mut hands = Hands::new(Log::default(), m);
            hands.play(&fight, None)
        };
        for (mode, hit_mode, says) in [
            (FightMode::Primary, 2, "primary mode only, 2 rounds fired"),
            (
                FightMode::Secondary,
                3,
                "secondary mode only, 10 rounds fired",
            ),
        ] {
            let mut m = battle(&[0, 0], 0);
            m.deals = [0, 10].into();
            let text = play(&mut m, mode).expect("fought");
            assert!(text.contains(says) && !text.contains(" used"), "{text}");
            assert_eq!(sent(&m, "attack", "hit_mode"), [hit_mode; 2]);
        }
        // One shot taken back is one too many, and a punch is no mode of it.
        let mut m = battle(&[0, 0], 0);
        m.deals = [0, 10, 10].into();
        m.taken_back = 1;
        let why = play(&mut m, FightMode::Secondary).expect_err("refused");
        assert!(why.contains("refused 1 of his"), "{why}");
        let mut m = battle(&[0, 0], 0);
        m.lists[0][1].rounds = 0;
        let why = play(&mut m, FightMode::Secondary).expect_err("nothing to fire");
        assert!(why.contains("no weapon in his hand"), "{why}");
        // The engine would say no more than that it is out of range.
        let mut m = battle(&[0, 0], 0);
        m.lists[0][1].pid = KNIFE;
        let why = play(&mut m, FightMode::Secondary).expect_err("one mode only");
        assert!(why.contains("PID 6 in his hand has no secondary"), "{why}");
        assert!(sent(&m, "attack", "target").is_empty());
    }

    /// An `attack` with a mode on critter 70, who is at peace with him.
    fn attacked(m: &mut Mock, mode: FightMode, hand: Option<i32>) -> Done {
        if m.mode == FIGHTING && m.points.turns == 4 {
            m.mode = 0;
            m.critters[0].opponent = 0;
        }
        let target = Target {
            name: "a.esm:000070".to_owned(),
            id: 70,
        };
        let play = Play::Fight {
            heal: None,
            mode: Some((mode, [KNIFE].into())),
            opening: Some(Opening { target, hand }),
            max_ticks: 6000,
            wait_for_combat: 300,
        };
        Hands::new(Log::default(), m).play(&play, None)
    }

    #[test]
    fn one_who_is_to_punch_or_kick_fires_no_weapon() {
        // A pistol in the right hand, the left one empty: he changes hands,
        // and strikes with that mode from the first blow to the last.
        for (mode, hit_mode, says) in [
            (FightMode::Punch, 4, "punch mode only; 3 shots"),
            (FightMode::Kick, 5, "kick mode only; 3 shots"),
        ] {
            let mut m = battle(&[0, 0], 0);
            m.deals = [0, 4, 10].into();
            let text = attacked(&mut m, mode, None).expect("struck");
            assert!(text.contains(says), "{text}");
            // The third of his first turn is refused: no points are left.
            assert_eq!(sent(&m, "attack", "hit_mode"), [hit_mode; 4]);
            assert_eq!((m.hand, m.lists[0][1].rounds), (0, 99), "not one round");
        }
        // Something in either hand: he cannot, and the step names both.
        let mut m = battle(&[0, 0], 0);
        m.put(PLAYER, KNIFE, 1);
        m.lists[0].last_mut().unwrap().flags = LEFT_HAND;
        let why = attacked(&mut m, FightMode::Punch, None).expect_err("no empty hand");
        assert!(
            why.contains(&format!("PID {PISTOL} in his hand and PID {KNIFE} in the")),
            "{why}"
        );
        assert!(sent(&m, "attack", "target").is_empty());
        // In a `fight` step, with the fight already on, the same.
        let mut m = battle(&[0, 0], 0);
        m.deals = [0, 10].into();
        let fight = Play::Fight {
            heal: None,
            mode: Some((FightMode::Kick, BTreeSet::new())),
            opening: None,
            max_ticks: 6000,
            wait_for_combat: 0,
        };
        let done = Hands::new(Log::default(), &mut m).play(&fight, None);
        done.expect("kicked");
        assert_eq!(sent(&m, "attack", "hit_mode"), [5, 5]);
        assert_eq!(m.lists[0][1].rounds, 99);
    }

    #[test]
    fn an_attack_with_a_mode_keeps_to_it_and_to_the_hand_and_target_named() {
        // A nearer enemy stands beside: whom the step names comes first.
        let mut m = battle(&[0, 0, 0], 0);
        m.critters.push(foe(71, 20_102));
        m.deals = [0, 10, 10].into();
        attacked(&mut m, FightMode::Secondary, None).expect("shot");
        assert_eq!(sent(&m, "attack", "target"), [70, 70, 71, 71]);
        assert_eq!(sent(&m, "attack", "hit_mode"), [3; 4]);
        // One blow that kills him is a fight won, not one that never began.
        let mut m = battle(&[0], 0);
        m.mode = 0;
        m.deals = [10].into();
        let mut hands = Hands::new(Log::default(), &mut m);
        let target = Target {
            name: "a.esm:000070".to_owned(),
            id: 70,
        };
        let play = Play::Fight {
            heal: None,
            mode: Some((FightMode::Primary, BTreeSet::new())),
            opening: Some(Opening { target, hand: None }),
            max_ticks: 6000,
            wait_for_combat: 300,
        };
        hands.play(&play, None).expect("shot dead");
        let slices = std::mem::take(&mut hands.slices);
        assert_eq!((slices.result, slices.killed), (Some("won"), vec![70]));
        // The empty left hand has no weapon's mode; the pistol stays silent.
        let mut m = battle(&[0, 0], 0);
        let why = attacked(&mut m, FightMode::Primary, Some(0)).expect_err("nothing there");
        assert!(why.contains("no weapon in his hand"), "{why}");
        // Nor has a weapon of one mode a second, and a refusal is no pass.
        let mut m = battle(&[0, 0], 0);
        m.lists[0][1].pid = KNIFE;
        let why = attacked(&mut m, FightMode::Secondary, None).expect_err("one mode");
        assert!(why.contains("has no secondary mode"), "{why}");
        assert!(sent(&m, "attack", "target").is_empty());
        let mut m = battle(&[0, 0], 0);
        m.refuse = ["Range, at 3 AP"].into();
        let why = attacked(&mut m, FightMode::Punch, None).expect_err("too far");
        assert!(why.contains("refused the attack: Range"), "{why}");
        assert_eq!(sent(&m, "attack", "target").len(), 1);
    }

    #[test]
    fn he_shoots_plainly_at_the_nearest_enemy_and_at_nobody_else() {
        // Two at five hexes: the lower number first. Nearer stand a friend
        // aside, one who fights nobody and one who fights another.
        let mut m = battle(&[0, 0, 0, 0], 0);
        let friend = Critter {
            team: 0,
            ..foe(50, 20_300)
        };
        let idle = Critter {
            opponent: 0,
            ..foe(51, 20_302)
        };
        let other = Critter {
            team: 9,
            opponent: 51,
            ..foe(52, 20_098)
        };
        m.critters = vec![foe(71, 20_105), friend, idle, other, foe(70, 20_095)];
        m.deals = [0, 10, 10].into();
        let (text, slices) = fought(&mut m);
        // Two shots a turn at 3 of 7 points.
        assert_eq!(sent(&m, "attack", "target")[..3], [70, 70, 71]);
        assert_eq!(slices.killed, [70, 71]);
        assert!(
            text.contains("3 shots, 2 hits, mean chance 40.0 %"),
            "{text}"
        );
        assert!(!text.contains("called"), "{text}");
        assert!(sent(&m, "attack", "target").iter().all(|t| *t >= 70));
        // The idle one of their side still stands: ended, not won.
        assert_eq!(slices.result, Some("ended"));
        let mut m = battle(&[0, 0], 0);
        m.deals = [10].into();
        assert_eq!(fought(&mut m).1.result, Some("won"));
    }

    #[test]
    fn he_does_not_shoot_through_a_friend_nor_at_one_behind_a_wall() {
        let mut m = battle(&[0, 0], 0);
        let friend = Critter {
            team: 0,
            opponent: 70,
            ..foe(50, 20_102)
        };
        m.critters = vec![foe(70, 20_105), friend, foe(71, 20_094)];
        m.deals = [10].into();
        fought(&mut m);
        assert_eq!(sent(&m, "attack", "target")[0], 71);
        // The engine names the wall: the next one is the target.
        let mut m = battle(&[0, 0], 0);
        m.critters.push(foe(71, 20_094));
        m.refuse = ["Obstructed, at 3 AP"].into();
        m.deals = [10].into();
        fought(&mut m);
        assert_eq!(sent(&m, "attack", "target")[..2], [70, 71]);
        // An attack that still plays, for long, is no wall: he waits
        // and shoots at the same one.
        let mut m = battle(&[0, 0], 0);
        m.critters.push(foe(71, 20_094));
        m.refuse = vec!["an attack is still playing"; 60].into();
        m.deals = [10].into();
        fought(&mut m);
        assert!(sent(&m, "attack", "target")[..61].iter().all(|t| *t == 70));
        // Nobody else to hit: he goes where he can.
        let mut m = battle(&[0, 0], 0);
        m.refuse = ["Obstructed, at 3 AP"].into();
        m.deals = [10].into();
        let (text, _) = fought(&mut m);
        assert!(text.contains("moves to reach one 1"), "{text}");
        assert_eq!(sent(&m, "attack", "target"), [70, 70]);
    }

    #[test]
    fn he_steps_closer_after_a_poor_shot_while_he_can_still_shoot() {
        // 60 - 4 * 12 = 12 %, 16 % a hex nearer, 20 % at ten.
        let mut m = battle(&[0, 0], 0);
        m.critters = vec![foe(70, 20_112)];
        m.points.action_points = 9;
        m.deals = [0, 10].into();
        let (text, _) = fought(&mut m);
        assert!(text.contains("steps for a better chance 2"), "{text}");
        assert!(
            text.contains("2 shots, 1 hits, mean chance 16.0 %"),
            "{text}"
        );
        // Without the points for a shot after it, he shoots instead.
        let mut m = battle(&[0], 0);
        m.critters = vec![foe(70, 20_112)];
        m.points.action_points = 6;
        fought(&mut m);
        assert!(sent(&m, "walk", "hex").is_empty());
    }

    #[test]
    fn an_empty_weapon_is_loaded_then_changed_and_fists_come_last() {
        let armed = |ammo, spare: Option<i32>, second: Option<i32>| {
            let mut m = battle(&[0, 0, 0], 0);
            m.lists[0][1].rounds = 0;
            if ammo {
                m.put(PLAYER, ROUNDS, 1);
            }
            for (rounds, flags) in [(spare, 0), (second, LEFT_HAND)] {
                if let Some(rounds) = rounds {
                    m.put(PLAYER, PISTOL, 1);
                    let entry = m.lists[0].last_mut().expect("put");
                    (entry.rounds, entry.flags) = (rounds, flags);
                }
            }
            m.deals = [10].into();
            m
        };
        let mut m = armed(true, Some(5), None);
        let (text, _) = fought(&mut m);
        assert!(
            text.contains("reloads 1") && !text.contains("changes"),
            "{text}"
        );
        // Out of the pack: the loaded one, not the empty one before it.
        let mut m = armed(false, Some(0), None);
        m.put(PLAYER, PISTOL, 1);
        m.lists[0].last_mut().expect("put").rounds = 4;
        let (text, _) = fought(&mut m);
        assert!(text.contains("changes of weapon (empty) 1"), "{text}");
        let held = m.lists[0].iter().find(|e| e.flags == RIGHT_HAND);
        assert_eq!(held.expect("held").rounds, 3);
        // The other hand's costs him nothing.
        let mut m = armed(false, None, Some(5));
        fought(&mut m);
        assert!(m.hand == 0 && !m.sent.iter().any(|r| r["physical_key"] == "KeyI"));
        let mut m = armed(false, Some(0), None);
        let (text, _) = fought(&mut m);
        assert!(text.contains("punches among them 1"), "{text}");
        // A weapon that does not reach is changed too.
        let mut m = armed(false, Some(5), None);
        m.lists[0][1].rounds = 9;
        m.refuse = ["Range, at 3 AP"].into();
        let (text, _) = fought(&mut m);
        assert!(text.contains("changes of weapon (too short) 1"), "{text}");
    }

    #[test]
    fn a_fight_that_throws_him_out_and_one_with_unseen_turns_say_so() {
        let mut m = battle(&[0, 0, 0, 0], 0);
        m.thrown = Some(6);
        assert_eq!(fought(&mut m).1.result, Some(fight::THROWN_OUT));
        for (skipped, void) in [(3, false), (4, true)] {
            let mut m = battle(&[0, 0, 0], 0);
            m.skipped = skipped;
            let (text, _) = fought(&mut m);
            assert!(
                text.contains(&format!("{skipped} turns no look saw")),
                "{text}"
            );
            assert_eq!(text.contains("VOID"), void, "{text}");
        }
    }

    #[test]
    fn a_fight_whose_every_shot_is_refused_is_no_result() {
        let mut m = battle(&[0, 0], 0);
        m.taken_back = 1000;
        let mut hands = Hands::new(Log::default(), &mut m);
        let why = hands.play(&fight(0), None).expect_err("refused");
        assert!(why.contains(fight::ALL_REFUSED), "{why}");
        // Some of them: told, and no more.
        let mut m = battle(&[0, 0, 0], 0);
        m.taken_back = 1;
        let (text, _) = fought(&mut m);
        assert!(text.contains(", refused 1 of "), "{text}");
        let (text, _) = fought(&mut battle(&[0, 0, 0], 0));
        assert!(!text.contains("refused"), "{text}");
    }

    #[test]
    fn a_fight_goes_on_over_a_change_of_storey() {
        let rounds = fought(&mut battle(&[0, 0, 0, 0], 0)).1.rounds;
        let mut m = battle(&[0, 0, 0, 0], 0);
        m.climbs = Some((6, true));
        let (text, slices) = fought(&mut m);
        assert_eq!((slices.result, slices.rounds), (Some("ended"), rounds));
        assert!(text.contains("changes of storey in the fight 1"), "{text}");
        // The one he left below is out of sight, not dead.
        let mut m = battle(&[0, 0, 0, 0], 0);
        m.climbs = Some((6, false));
        assert_eq!(fought(&mut m).1.result, Some("ended"));
    }

    #[test]
    fn a_fight_in_which_nothing_goes_on_ends_with_a_word() {
        let stuck = |m: &mut Mock| {
            let mut hands = Hands::new(Log::default(), m);
            let why = hands.play(&fight(0), None).expect_err("stuck");
            (why, hands.log.now() / 16)
        };
        // Whatever the engine says to it, no action of his is taken.
        for (says, words) in [
            ("combat has the input locked", "for 900 ticks, in his turn"),
            ("an attack is still playing", "for 880 ticks"),
        ] {
            let mut m = battle(&[0], 0);
            m.refuse = vec![says; 200].into();
            let (why, ticks) = stuck(&mut m);
            assert!(why.contains(HUNG) && why.contains(words), "{why}");
            assert!(ticks < 1000, "{ticks}");
            // For as long as the longest seen it is an animation.
            let mut m = battle(&[0], 0);
            m.refuse = vec![says; 50].into();
            fought(&mut m);
        }
        // A dialogue lies over it.
        let mut m = battle(&[0; 300], 0);
        m.mode |= mode::DIALOGUE;
        let (why, ticks) = stuck(&mut m);
        assert!(why.contains(HUNG) && why.contains("0x4 of it"), "{why}");
        assert!((400..500).contains(&ticks), "{ticks}");
    }

    #[test]
    fn use_item_only_when_a_limb_is_crippled() {
        let using = Play::UseItem {
            item: item(PILL),
            from_hand: false,
            only_below: None,
            if_injured: true,
        };
        for (limbs, mends, left, says) in [
            (0, true, 2, "crippled: none: nothing used"),
            (4, true, 1, "; crippled before: left leg, after: none"),
            (
                0x24,
                false,
                1,
                "; crippled before: left leg, right arm, after: left leg, right arm",
            ),
        ] {
            let mut m = Mock {
                points: Vitals {
                    hit_points: 50,
                    most: 50,
                    limbs,
                    ..Vitals::default()
                },
                mends,
                ..Mock::default()
            };
            m.put(PLAYER, PILL, 2);
            let row = play(&mut m, &using).expect("a row");
            assert!(row.ends_with(says), "{row}");
            assert_eq!(m.held(PLAYER, PILL), left);
        }
    }

    #[test]
    fn use_item_only_below_a_share_of_his_hit_points() {
        let left_of_fifty = |hit_points| Vitals {
            hit_points,
            most: 50,
            ..Vitals::default()
        };
        let using = |pid| Play::UseItem {
            item: item(pid),
            from_hand: false,
            only_below: Some(60),
            if_injured: false,
        };
        // 30 of 50 is 60 percent, not below it; without a pill it is no fault.
        for (points, pills, left, says) in [
            (29, 2, 1, "hit points 29 of 50, below 60 %: "),
            (
                30,
                2,
                2,
                "hit points 30 of 50, not below 60 %: nothing used",
            ),
            (
                50,
                0,
                0,
                "hit points 50 of 50, not below 60 %: nothing used",
            ),
        ] {
            let mut m = Mock {
                points: left_of_fifty(points),
                ..Mock::default()
            };
            if pills > 0 {
                m.put(PLAYER, PILL, pills);
            }
            let row = play(&mut m, &using(PILL)).expect("a row");
            assert!(row.starts_with(says), "{row}");
            assert_eq!((m.held(PLAYER, PILL), m.mode), (left, 0));
        }
        let mut m = Mock {
            points: left_of_fifty(29),
            ..Mock::default()
        };
        let err = play(&mut m, &using(PILL)).expect_err("none carried");
        assert!(
            err.contains("29 of 50") && err.contains("not carried"),
            "{err}"
        );
    }

    #[test]
    fn a_click_on_a_busy_player_is_sent_again_and_then_given_up() {
        let line = r#"{"command_id":1,"kind":"bot","action":{"op":"interact","target":8}}"#;
        assert!(clicks(line));
        assert!(!clicks(r#"{"kind":"bot","action":{"op":"dialogue"}}"#));
        // Busy twice: the third sending is the step's record.
        let mut m = Mock {
            busy: 2,
            ..Mock::default()
        };
        let mut shift = 0;
        let mut hands = Hands::new(Log::default(), &mut m);
        let id = hands.planned_click(line, &mut shift).expect("sent");
        let sent = |m: &Mock| m.sent.iter().filter(|r| r["kind"] == "bot").count();
        assert!(shift >= u64::from(2 * BUSY_WAIT) * 16);
        assert_eq!(sent(&m), 3);
        assert_eq!(m.command, id);
        // Busy for good: given up, and the last refusal is the step's.
        let mut m = Mock {
            busy: u32::MAX,
            ..Mock::default()
        };
        let mut hands = Hands::new(Log::default(), &mut m);
        let id = hands.planned_click(line, &mut 0).expect("sent");
        assert_eq!(sent(&m), BUSY_TRIES as usize + 1);
        assert!(m.refusals.iter().any(|(i, why)| *i == id && why == BUSY));
    }

    #[test]
    fn a_row_says_when_closing_the_inventory_closed_a_reader() {
        let using = Play::UseItem {
            item: item(CAPS),
            from_hand: false,
            only_below: None,
            if_injured: false,
        };
        let mut m = Mock {
            note: true,
            ..Mock::default()
        };
        m.put(PLAYER, CAPS, 1);
        let row = play(&mut m, &using).expect("used");
        assert!(row.contains("reader closed"), "{row}");
        assert_eq!((m.reading, m.mode), (false, 0));
        let mut m = Mock::default();
        m.put(PLAYER, PILL, 1);
        let pill = Play::UseItem {
            item: item(PILL),
            from_hand: false,
            only_below: None,
            if_injured: false,
        };
        let row = play(&mut m, &pill).expect("swallowed");
        assert!(!row.contains("reader"), "{row}");
    }

    #[test]
    fn barter_trades_goods_and_pays_the_rest_in_caps() {
        let mut m = Mock {
            mode: mode::DIALOGUE,
            trades: true,
            ..Mock::default()
        };
        m.put(PLAYER, COAT, 2);
        m.put(PLAYER, CAPS, 40);
        m.put(MERCHANT, PISTOL, 1);
        m.put(MERCHANT, PILL, 6);
        let trade = |caps: Option<Item>| Play::Barter {
            buy: vec![(item(PILL), Some(4))],
            sell: vec![(item(COAT), Some(1))],
            caps,
        };
        let err = play(&mut m, &trade(None)).expect_err("30 short");
        assert!(err.contains("asks 40") && err.contains("worth 10"), "{err}");
    }

    #[test]
    fn barter_with_caps_and_without_a_merchant() {
        let mut m = Mock {
            mode: mode::DIALOGUE,
            trades: true,
            ..Mock::default()
        };
        m.put(PLAYER, COAT, 2);
        m.put(PLAYER, CAPS, 40);
        m.put(MERCHANT, PILL, 6);
        let trade = Play::Barter {
            buy: vec![(item(PILL), Some(4))],
            sell: vec![(item(COAT), Some(1))],
            caps: Some(item(CAPS)),
        };
        let done = play(&mut m, &trade).expect("traded");
        assert!(done.contains("caps 40 before, 10 after"), "{done}");
        assert_eq!((m.held(PLAYER, PILL), m.held(PLAYER, COAT)), (4, 1));
        assert_eq!(m.mode, mode::DIALOGUE, "back in the dialogue");
        m.trades = false;
        let err = play(&mut m, &trade).expect_err("no merchant");
        assert!(
            err.contains("not open") && err.contains("a dialogue"),
            "{err}"
        );
    }

    #[test]
    fn barter_counts_packs_of_ammunition_that_join() {
        let trade = |m: &mut Mock| {
            let play_it = Play::Barter {
                buy: vec![(item(ROUNDS), Some(2))],
                sell: vec![(item(COAT), Some(1))],
                caps: Some(item(CAPS)),
            };
            play(m, &play_it)
        };
        let fresh = |joins, lose| {
            let mut m = Mock {
                mode: mode::DIALOGUE,
                trades: true,
                joins,
                lose,
                ..Mock::default()
            };
            m.put(PLAYER, ROUNDS, 9);
            m.put(PLAYER, COAT, 1);
            m.put(PLAYER, CAPS, 100);
            m.put(MERCHANT, ROUNDS, 6);
            m
        };
        // Nine packs and two are ten: nothing is lost.
        let mut m = fresh(true, false);
        trade(&mut m).expect("traded");
        assert_eq!(m.held(PLAYER, ROUNDS), 10);
        let mut m = fresh(false, false);
        trade(&mut m).expect("traded");
        assert_eq!(m.held(PLAYER, ROUNDS), 11);
        // Two packs fewer than bought is a loss.
        let err = trade(&mut fresh(true, true)).expect_err("a pack is gone");
        assert!(err.contains("had 9") && err.contains("has"), "{err}");
    }

    #[test]
    fn a_skill_is_used_until_it_works_or_its_tries_are_over() {
        let mut m = Mock {
            needs: 3,
            ..Mock::default()
        };
        m.object.locked = true;
        let err = play(&mut m, &skill(2, Worked::Unlocked)).expect_err("two tries");
        assert!(err.contains("still locked after 2 tries"), "{err}");
        let done = play(&mut m, &skill(5, Worked::Unlocked)).expect("picked");
        assert!(done.contains("unlocked at try 1"), "{done}");
        let err = play(&mut m, &skill(5, Worked::Unlocked)).expect_err("open");
        assert!(err.contains("nothing to pick"), "{err}");
        // The engine refuses the use itself.
        m.needs = 0;
        let err = play(&mut m, &skill(1, Worked::Used)).expect_err("refused");
        assert!(err.contains("the engine refused"), "{err}");
    }

    #[test]
    fn a_healing_skill_is_judged_by_the_clock_and_its_own_refusal() {
        let heal = |skill| Play::Skill {
            skill,
            target: None,
            tries: 1,
            worked: Worked::Used,
        };
        // Accepted, and nothing happens (a use on oneself the engine drops).
        let mut m = Mock {
            needs: 1,
            ..Mock::default()
        };
        let err = play(&mut m, &heal(FIRST_AID)).expect_err("nothing happened");
        assert!(err.contains("did nothing"), "{err}");
        assert!(err.contains("known engine fault"), "{err}");
        // The routine runs: its time passes.
        m.charge = 18_000;
        let done = play(&mut m, &heal(FIRST_AID)).expect("ran");
        assert!(done.contains("18000 ticks"), "{done}");
        let err = play(&mut m, &heal(DOCTOR)).expect_err("too little for a doctor");
        assert!(err.contains("did nothing"), "{err}");
        // A refusal of an earlier record that is told late is not this one's.
        m.refusals.push_back((1, "no town map is open".to_owned()));
        play(&mut m, &heal(FIRST_AID)).expect("an old refusal");
    }

    #[test]
    fn a_hack_stops_at_the_locks_attempts() {
        let hacked = |attempts| Worked::Hacked {
            unlocked: 700,
            attempts,
        };
        // The skill use opens the lock screen and counts as one here.
        let mut m = Mock {
            needs: 3,
            ..Mock::default()
        };
        let done = play(&mut m, &skill(5, hacked(4))).expect("hacked");
        assert!(done.contains("at attempt 2"), "{done}");
        let mut m = Mock {
            needs: 9,
            ..Mock::default()
        };
        let err = play(&mut m, &skill(5, hacked(3))).expect_err("locked out");
        assert!(err.contains("in 3 attempts"), "{err}");
        let global = Worked::Global {
            name: "MF_G".to_owned(),
            index: 700,
            compare: Compare::Eq,
            value: 1,
        };
        let mut m = Mock {
            needs: 2,
            ..Mock::default()
        };
        let done = play(&mut m, &skill(3, global)).expect("it holds");
        assert!(done.contains("MF_G holds at try 2"), "{done}");
    }
}
