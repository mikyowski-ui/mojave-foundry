//! A scenario compiled against a build's story index (contracts 13.5):
//! the engine's input log (its `--replay-inputs` format: keys, ticks, the
//! autoplay agent's logged actions and debug commands), the state probe's
//! program spec, and per step what it sent and what it checks. Pure: no
//! file, no engine, so that it is tested alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use emit::look::CUE_KEY;
use emit::probe::{COUNT_KEY, EquipSet, PROBE_KEY, ProbeSpec, SkillSet};
use serde_json::{Value, json};

use super::index::{IndexExit, StoryIndex};
use super::play::{HAND_MODE, Item, Opening, Play, Target, Worked};
use super::scenario::{
    Action, AreaRef, AttackMode, Compare, Count, Place, Scenario, Step, Take, Until, skill_number,
};

/// Ticks between the selection screen's keys (as `scripts/tb/hub.py`).
const NEW_GAME_KEY_TICKS: u32 = 100;
/// Ticks after the new game before the first step.
const NEW_GAME_SETTLE: u32 = 300;
/// The player's map object id.
pub(super) const PLAYER: u32 = 1;
/// The town map's Town/World button, a 15 by 15 square at (520, 439) of
/// the 640 by 480 frame: its centre, where a travel clicks.
const TOWN_WORLD_BUTTON: (f64, f64) = (527.5, 446.5);
/// Ticks a travel waits after its first world map order, by default.
const TRAVEL_WAIT: u32 = 600;
/// Ticks after the last order (the entry's wait is 300 ms).
const ENTRY_TICKS: u32 = 60;
/// The orders a travel gives after its first, each `ARRIVAL_TICKS` apart:
/// the engine heads for a city at a point jittered by up to 16 pixels a
/// side and enters it only when the party stands inside its circle
/// (radius 7, 13 or 20), so a journey can end beside the circle. A player
/// then clicks the town again: inside, it enters; outside, a short journey
/// to a new point. At least this many (a long journey ends within them),
/// and more to a small circle ([`arrival_orders`]). Once another screen is
/// in front the order is refused, which leaves no line.
const ARRIVAL_ORDERS: u32 = 30;
/// The chance that every journey of a travel ends beside the circle is kept
/// below this: 30 orders missed a Small circle about once in 200 travels,
/// which read as a map that does not load.
const ARRIVAL_MISS: f64 = 1e-6;
/// Ticks between those orders: a short journey of up to 45 pixels over
/// the slowest terrain (one pixel in three iterations, two iterations a
/// 41 ms pass) and the entry's wait.
const ARRIVAL_TICKS: u32 = 200;

/// The orders a travel gives after its first to an area whose circle has
/// `radius`: [`ARRIVAL_ORDERS`], or as many as [`ARRIVAL_MISS`] asks for.
fn arrival_orders(radius: i32) -> u32 {
    let miss = 1.0 - emit::city::arrival_share(radius);
    let wanted = (ARRIVAL_MISS.ln() / miss.ln()).ceil();
    (wanted as u32).max(ARRIVAL_ORDERS)
}

/// One layer of the run's mod stack: id, version, manifest bytes' FNV-1a.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLayer {
    pub id: String,
    pub version: String,
    pub manifest_fnv: u64,
}

/// What an assertion checks, resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    QuestStage {
        quest: String,
        stage_global: u32,
        stage: i32,
        compare: Compare,
        /// The stage's done bit, and whether it must be set.
        done: Option<(u32, u32, bool)>,
    },
    Gvar {
        name: String,
        index: u32,
        value: i32,
        compare: Compare,
        mask: Option<i32>,
    },
    Map {
        stem: String,
        number: u32,
    },
    Inventory {
        item: String,
        pid: u32,
        count: u32,
    },
    Message {
        text: String,
    },
    ZeroRefusals,
    Hour {
        from: u8,
        to: u8,
    },
    /// The target's placed entries; the probe looks each up by id.
    Visible {
        target: String,
        candidates: Vec<Candidate>,
        hidden: bool,
        near: Option<(i32, i32)>,
    },
    AreaKnown {
        area: u32,
        name: String,
        known: bool,
    },
    /// A kill press (a precondition): the target's placed entries, the
    /// probe kills those it finds on the player's map.
    Killed {
        target: String,
        candidates: Vec<Candidate>,
    },
    /// The player's crippled limbs, no more and no less.
    Injured {
        limbs: i32,
    },
    /// Whether the player wears or holds an item (its slot, read by PID).
    Equipped {
        item: String,
        pid: u32,
        equipped: bool,
    },
    /// A travel's two probes: the area's known state before, the map and
    /// its area after.
    Travel {
        area: u32,
        name: String,
        /// The entrance taken.
        entrance: Option<TravelEntrance>,
        before: u32,
        after: u32,
        /// The `command_id`s of its first and last world map orders.
        orders: (u64, u64),
    },
    /// The assertion's names did not resolve: it fails with this.
    Unresolved(String),
}

/// The entrance a travel takes: its slot, label, and map (stem, number)
/// when the build has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TravelEntrance {
    pub slot: usize,
    pub label: String,
    pub map: Option<(String, u32)>,
}

/// One placed entry of an `assert_visible` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub reference: String,
    pub map: String,
    pub map_number: u32,
    /// The id the engine gives it; `Err` why it has none the runner knows.
    pub id: Result<u32, String>,
    pub pid: Option<u32>,
    pub hex: i32,
    pub elevation: u8,
    pub presence: bool,
}

/// One step, compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct StepPlan {
    pub number: usize,
    pub label: String,
    pub kind: &'static str,
    /// What the step sent, for the table.
    pub sent: String,
    /// Ordinals (from 0) of the debug records the step sent.
    pub debug: Vec<usize>,
    /// The probe press (from 1) an assertion reads, or a skill setting
    /// shows in.
    pub probe: Option<u32>,
    pub check: Option<Check>,
    /// For a skill setting: the skill and the value wanted.
    pub set: Option<(u32, i32)>,
    /// For experience given: the amount.
    pub experience: Option<i32>,
    /// For an item put on (`true`) or taken off: its PID.
    pub equip: Option<(u32, bool)>,
    /// Played while the engine runs (`super::play`): its outcome is the
    /// step's evidence.
    pub live: bool,
    /// For a fight: the log record's `command_id`, and the result wanted
    /// (`None`: the player comes out alive, `won` or `ended`), and whether
    /// the player asks to end combat after it.
    pub fight: Option<(u64, Option<String>, bool)>,
    /// A fight played live in slices (`heal_below`): the engine gives a row
    /// for each, and `fight` names the joined one.
    pub sliced: bool,
    /// For a fight or an attack with a named target: whose death is asked.
    pub foe: Option<Foe>,
    /// The probe press taken just before the step's input (a walk onto an
    /// exit grid, in a played run): it reads the map the walk starts from.
    pub before: Option<u32>,
    /// For a talk or an attack: the engine id of the target, and its
    /// reference.
    pub target: Option<(u32, String)>,
    /// A talk's other person (`or`), the same way.
    pub other: Option<(u32, String)>,
    /// The log record of the agent action whose outcome the engine's
    /// `bot outcome` and `bot approach ended` lines name (a played walk).
    pub command: Option<u64>,
    /// An `attack` that opens as the active hand does: the planned line of
    /// its attack record (a live step reads the hand before it).
    pub hand: Option<usize>,
    /// A `key` or `click` meant for the world map (`"on": "world_map"`).
    pub on_world_map: bool,
    /// The `command_id`s of the step's `bot` records: the engine says of
    /// each whether it took it.
    pub bots: Vec<u64>,
    /// The record that asks, at the step's end, whether the player lives.
    pub alive: Option<u64>,
    /// The record that asks, after a `reader` step, whether a reader is
    /// open.
    pub open_query: Option<u64>,
    /// The record that asks, just before a step that needs the world,
    /// whether a reader is open: the engine takes a walk under one and
    /// never walks it, and opens no inventory.
    pub reader_before: Option<u64>,
    /// The global a named reader entry is shown by.
    pub offered: Option<Offered>,
    /// Where a `walk` goes.
    pub goal: Option<WalkGoal>,
    /// A played walk onto an exit grid, judged by the maps two probes read.
    pub walk: Option<Walk>,
    /// The debug teleports of the step that count as shortcuts (an `exit`
    /// or `travel_area` of a scenario that is not a played run): the
    /// distance each moved the player, in hexes (`None`: not known).
    pub teleports: Vec<Option<i32>>,
}

/// What a reader entry's label says of when it is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub reader: String,
    pub label: String,
    pub global: u32,
    pub min: i32,
}

/// The kinds of step an open reader makes empty.
pub(super) const NEEDS_THE_WORLD: [&str; 9] = [
    "walk", "exit", "use", "talk", "pickup", "loot", "attack", "equip", "use_item",
];

/// What a step says it sent to end a talk.
pub(super) const ESCAPE_SENT: &str = "dialogue ended (Esc)";

/// Where a `walk` step goes, and what the build's maps put there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkGoal {
    pub hex: i32,
    pub elevation: u8,
    pub may_stop: bool,
    /// Who or what stands on the hex as the maps are written (a person
    /// may have moved since).
    pub taken: Option<String>,
}

/// Whom a fight is for: the step passes only when it is dead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foe {
    /// Its engine id, as the `killed` lists of the `fights` rows name it.
    pub id: u32,
    pub reference: String,
    /// The scenario says that it may be alive after the fight.
    pub may_live: bool,
}

/// A walk onto an exit grid, to be judged by the map it ended on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// The probe presses before the walk and after it.
    pub before: u32,
    pub after: u32,
    /// The exit grid's hex, and where it leads (a map number: -1 the town
    /// map, 0 or -2 the world map; the map's stem when it is a map).
    pub exit_hex: i32,
    pub to_map: i32,
    pub to_stem: Option<String>,
    pub to_elevation: i32,
}

/// A step played while the engine runs, and where in the log it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStep {
    /// The planned lines before it.
    pub line: usize,
    /// The step's number in the scenario.
    pub number: usize,
    pub play: Play,
    pub wait: Option<u32>,
}

/// The compiled run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunPlan {
    /// The planned log. With live steps the run's own log is longer: what
    /// they send stands between these lines.
    pub lines: Vec<String>,
    /// Which of [`Self::lines`] press again what a quick load forgot
    /// (indices). A live run makes up its own, for it has pressed more.
    pub made_up: BTreeSet<usize>,
    /// The steps played while the engine runs, in order.
    pub live: Vec<LiveStep>,
    pub probe: ProbeSpec,
    pub start_map: String,
    /// The maps the scenario stands on or walks through, in lower case
    /// (what a map the engine loads is measured against).
    pub maps_asked: Vec<String>,
    pub steps: Vec<StepPlan>,
    /// Probe presses in all.
    pub probes: u32,
    /// Debug records in all.
    pub debug_records: usize,
    /// Simulated milliseconds at the end.
    pub elapsed_ms: u64,
}

/// A reader entry no number key chooses: it plays nothing, and the engine's
/// refusal says whether a reader is open.
pub(super) fn reader_query() -> Value {
    json!({"op": "reader_entry", "index": 98})
}

/// A fight of no ticks: it changes nothing, and its `fight finished` line
/// gives the player's hit points (0 when the game is over).
pub(super) fn alive_query() -> Value {
    json!({"op": "fight", "max_ticks": 0, "wait_for_combat": 0})
}

/// An input log being written: its lines, the clock, and the debug records.
#[derive(Debug, Default)]
pub struct Log {
    lines: Vec<String>,
    now: u64,
    debug: usize,
    /// Lines handed to the engine already (a live run).
    sent: usize,
    presses: Presses,
    /// The lines that press again what a quick load forgot (indices).
    made_up: BTreeSet<usize>,
}

/// The quick load's key.
const LOAD_KEY: &str = "F7";
/// Ticks after which a quick load is done.
const LOADED: u32 = 2;

/// How often the story probe's two counting keys went down. The programs
/// count in their variables, which begin at 0 again after a load.
#[derive(Debug, Default)]
struct Presses {
    cues: u32,
    probes: u32,
    /// Ticks since a load key whose counts are not made up yet.
    load: Option<u32>,
    /// The probe presses since then: the load swallowed them.
    swallowed: u32,
    /// A load key went down in this log.
    loads: bool,
}

impl Log {
    /// The lines written since the last call.
    pub(super) fn unsent(&mut self) -> Vec<String> {
        let from = std::mem::replace(&mut self.sent, self.lines.len());
        self.lines[from..].to_vec()
    }
    pub(super) fn into_lines(self) -> Vec<String> {
        self.lines
    }
    pub(super) fn now(&self) -> u64 {
        self.now
    }
    /// A planned line written into this log: numbered anew, its clock moved
    /// on by `shift` milliseconds; the record's number here. A line the plan
    /// has `made_up` after a quick load is left out: this log makes up what
    /// it has pressed itself, else everything would be pressed twice.
    pub(super) fn planned(&mut self, line: &str, made_up: bool, shift: u64) -> Result<u64, String> {
        if made_up {
            return Ok(self.lines.len() as u64);
        }
        let mut record: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if let Value::Object(map) = &mut record {
            map.remove("command_id");
            if let Some(now) = map.get("now_ms").and_then(Value::as_u64) {
                self.now = now + shift;
                map.insert("now_ms".to_owned(), json!(self.now));
            }
        }
        self.push(record);
        Ok(self.lines.len() as u64)
    }
    fn push(&mut self, record: Value) {
        if record["kind"] == "tick" {
            if let Some(ticks) = &mut self.presses.load {
                *ticks += 1;
            }
        } else if record["kind"] == "key" && record["pressed"] == true {
            let key = record["physical_key"].as_str();
            if matches!(key, Some(CUE_KEY | PROBE_KEY)) && self.presses.load >= Some(LOADED) {
                self.count_again();
            }
            match key {
                Some(CUE_KEY) => self.presses.cues += 1,
                Some(PROBE_KEY) => {
                    self.presses.probes += 1;
                    self.presses.swallowed += u32::from(self.presses.load.is_some());
                }
                Some(LOAD_KEY) => {
                    (self.presses.load, self.presses.swallowed) = (Some(0), 0);
                    self.presses.loads = true;
                }
                _ => {}
            }
        }
        self.write(record);
    }
    /// The first press of a counting key after a load: what was pressed
    /// before it is pressed again, so that each step reads its own objects.
    /// The answers bear numbers heard already and are passed over. A probe
    /// that did its deeds before the load is only counted.
    fn count_again(&mut self) {
        self.presses.load = None;
        let swallowed = std::mem::take(&mut self.presses.swallowed);
        for (key, n) in [
            (CUE_KEY, self.presses.cues),
            (COUNT_KEY, self.presses.probes - swallowed),
            (PROBE_KEY, swallowed),
        ] {
            for _ in 0..n {
                for pressed in [true, false] {
                    self.made_up.insert(self.lines.len());
                    self.write(
                        json!({"kind": "key", "physical_key": key, "pressed": pressed, "repeat": false}),
                    );
                }
            }
        }
    }
    fn write(&mut self, mut record: Value) {
        if let Value::Object(map) = &mut record {
            let mut out = serde_json::Map::new();
            out.insert("command_id".to_owned(), json!(self.lines.len() + 1));
            out.extend(std::mem::take(map));
            record = Value::Object(out);
        }
        self.lines.push(record.to_string());
    }
    pub(super) fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.now += 16;
            self.push(json!({"kind": "tick", "now_ms": self.now}));
        }
    }
    pub(super) fn key(&mut self, key: &str) {
        for pressed in [true, false] {
            self.push(
                json!({"kind": "key", "physical_key": key, "pressed": pressed, "repeat": false}),
            );
        }
    }
    /// A left click at a screen point: the pointer moves there, presses
    /// and releases (the engine's replay `pointer_button` records).
    pub(super) fn click(&mut self, x: u32, y: u32, to: Option<(u32, u32)>) {
        self.point_at(x, y);
        self.button("Left", true);
        if let Some((x, y)) = to {
            self.point_at(x, y);
        }
        self.button("Left", false);
    }
    pub(super) fn point_at(&mut self, x: u32, y: u32) {
        self.push(json!({"kind": "pointer_moved", "x": f64::from(x), "y": f64::from(y)}));
        self.ticks(2);
    }
    pub(super) fn button(&mut self, button: &str, pressed: bool) {
        self.push(json!({"kind": "pointer_button", "button": button, "pressed": pressed}));
        self.ticks(2);
    }
    fn debug(&mut self, command: Value) -> usize {
        self.push(json!({"kind": "debug", "command": command}));
        self.debug += 1;
        self.debug - 1
    }
    /// An agent action; its record number (the engine's `command_id`).
    pub(super) fn bot(&mut self, action: Value) -> u64 {
        self.push(json!({"kind": "bot", "action": action}));
        self.lines.len() as u64
    }
}

/// The screen the planner believes is in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Front {
    Map,
    TownMap,
    WorldMap,
}

/// Where the planner believes the player is, and the map the game
/// started on.
struct Where {
    map: String,
    elevation: Option<u8>,
    first: String,
    front: Front,
    /// A played run (`no_shortcuts`): no debug teleport is sent to take an
    /// exit grid.
    played: bool,
    /// The player's hex, where the plan knows it (a teleport or a walk put
    /// the player there, an exit grid brought the player to it).
    hex: Option<i32>,
    /// The elevation and hex of the last walk or interact target, near
    /// where the player is when its own hex is not known.
    aim: Option<(u8, i32)>,
}

/// What the probe reads, gathered while compiling.
#[derive(Default)]
struct Reads {
    globals: BTreeSet<u32>,
    items: BTreeSet<u32>,
    /// Item PIDs whose slot every press reads.
    equipped: BTreeSet<u32>,
    areas: BTreeSet<u32>,
    current_area: bool,
    /// Per press (index 0 the first), object ids.
    objects: Vec<Vec<u32>>,
    presses: u32,
    /// Every press reads the interface and the game mode (a played walk
    /// onto an exit grid is judged by them).
    interface: bool,
    /// Every press reads who the open dialogue is with (a talk or attack).
    dialogue: bool,
    /// Every press reads the active hand's item and its charges (an attack).
    hand: bool,
}

impl Reads {
    /// One probe press: F8, then three ticks.
    fn press(&mut self, log: &mut Log) -> u32 {
        self.presses += 1;
        log.key(PROBE_KEY);
        log.ticks(3);
        self.presses
    }
    /// A probe press with no tick after it, so that it takes no game time
    /// from the step it stands before or after.
    fn note(&mut self, log: &mut Log) -> u32 {
        self.presses += 1;
        log.key(PROBE_KEY);
        self.presses
    }
    fn objects_at(&mut self, press: u32, ids: impl IntoIterator<Item = u32>) {
        if self.objects.len() < press as usize {
            self.objects.resize(press as usize, Vec::new());
        }
        let group = &mut self.objects[press as usize - 1];
        for id in ids {
            if !group.contains(&id) {
                group.push(id);
            }
        }
    }
}

fn here_ref<'a>(
    index: &'a StoryIndex,
    r: &str,
    at: &Where,
) -> Result<&'a super::index::IndexRef, String> {
    let found = index.reference(r, Some(&at.map))?;
    if !found.map.eq_ignore_ascii_case(&at.map) {
        return Err(format!(
            "`{r}` is on map `{}`, not on `{}` where the player is: go there first \
             (goto_map, exit or town_entrance)",
            found.map, at.map
        ));
    }
    Ok(found)
}

/// Compiles `scenario` for the build `index` describes, with the run's mod
/// stack `stack` (the layers the engine mounts that carry scripts).
pub fn compile(
    scenario: &Scenario,
    index: &StoryIndex,
    stack: &[StackLayer],
) -> Result<RunPlan, String> {
    let start_map = scenario
        .start_map
        .clone()
        .unwrap_or_else(|| index.start_map.clone());
    if index.map_number(&start_map).is_none() {
        return Err(format!(
            "start map `{start_map}` is not a map of this build ({})",
            index
                .maps
                .iter()
                .map(|m| m.stem.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // The scenario says fo3 or fnv; the index the game's id.
    let same_game = |short: &str| match short {
        "fo3" => index.game == "fallout3" || index.game == "fo3",
        "fnv" => index.game == "falloutnv" || index.game == "fnv",
        _ => false,
    };
    if let Some(game) = &scenario.game
        && !index.game.is_empty()
        && !same_game(game)
    {
        return Err(format!(
            "the scenario is for {game}, the build is of {}",
            index.game
        ));
    }
    let mut log = Log::default();
    let mut live = Vec::new();
    log.push(json!({"kind": "surface", "width": 640, "height": 480}));
    let mods: Vec<Value> = stack
        .iter()
        .map(|l| {
            json!({"id": l.id, "version": l.version, "manifest": format!("{:016X}", l.manifest_fnv), "settings": {}})
        })
        .collect();
    log.push(json!({"kind": "mod_stack", "api": 1, "mods": mods}));
    log.push(json!({"kind": "enhanced", "settings": {
        "viewport_mode": "fixed_640x480", "default_zoom": 1.0, "smooth_camera": false,
        "roof_peek": "vanilla", "ui_scale": null, "camera_follow": "step"}}));
    // The new game: movies skipped, New Game, the premade, the hand-off.
    let mut keys = vec!["Space", "Space", "KeyN"];
    keys.extend(std::iter::repeat_n("ArrowRight", scenario.premade as usize));
    keys.extend(["KeyT", "Space"]);
    for k in keys {
        log.ticks(NEW_GAME_KEY_TICKS);
        log.key(k);
        log.ticks(1);
    }
    log.ticks(NEW_GAME_SETTLE);

    let mut at = Where {
        map: start_map.clone(),
        elevation: None,
        first: start_map.clone(),
        front: Front::Map,
        played: scenario.no_shortcuts,
        hex: None,
        aim: None,
    };
    let mut probe = ProbeSpec {
        simulated_health: scenario.simulated_health,
        ..ProbeSpec::default()
    };
    let mut reads = Reads::default();
    let mut sets: Vec<Vec<SkillSet>> = Vec::new();
    let mut experience: Vec<Vec<i32>> = Vec::new();
    let mut marks: Vec<Vec<u32>> = Vec::new();
    let mut or_bits: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut equips: Vec<Vec<EquipSet>> = Vec::new();
    let mut kills: Vec<Vec<u32>> = Vec::new();
    let mut injures: Vec<i32> = Vec::new();
    let mut steps = Vec::new();
    let mut errors = Vec::new();
    let mut previous_assert = false;
    let mut asked: BTreeSet<String> = BTreeSet::new();
    for step in &scenario.steps {
        asked.insert(at.map.to_ascii_lowercase());
        let mut plan = StepPlan {
            number: step.number,
            label: step.label(),
            kind: step.action.kind(),
            sent: String::new(),
            debug: Vec::new(),
            probe: None,
            check: None,
            set: None,
            experience: None,
            equip: None,
            live: false,
            fight: None,
            sliced: false,
            foe: None,
            before: None,
            target: None,
            other: None,
            command: None,
            hand: None,
            on_world_map: step.on_world_map,
            bots: Vec::new(),
            alive: None,
            open_query: None,
            reader_before: None,
            offered: None,
            goal: None,
            walk: None,
            teleports: Vec::new(),
        };
        if step.action.is_assertion() {
            // One probe for a run of assertions.
            if !previous_assert {
                reads.press(&mut log);
            }
            let presses = reads.presses;
            plan.probe = Some(presses);
            plan.check = Some(check_of(step, index, &at, &mut reads));
            // A map the scenario asserts is where the next steps act: a
            // transition no step of the plan makes (a script's MoveTo, an
            // elevator's menu) is known to the plan from here on.
            if let Action::AssertMap { map } = &step.action
                && index.map_number(map).is_some()
                && !at.map.eq_ignore_ascii_case(map)
            {
                at.map = map.clone();
                at.elevation = None;
            }
            plan.sent = format!("read at probe {presses}");
            previous_assert = true;
            steps.push(plan);
            continue;
        }
        previous_assert = false;
        match play_of(step, index, &at) {
            Ok(Some((play, sent))) => {
                let (target, attack) = match &step.action {
                    Action::Fight { target, .. } => (target.as_ref(), false),
                    Action::Attack { target, .. } => (Some(target), true),
                    _ => (None, false),
                };
                let fight = match &step.action {
                    Action::Fight {
                        expect,
                        target_may_live,
                        ..
                    }
                    | Action::Attack {
                        expect,
                        target_may_live,
                        ..
                    } => {
                        let mut looked_up = None;
                        if let Some(target) = target {
                            match target_id(index, target, &at) {
                                Ok((found, id)) => {
                                    looked_up = Some((id, found.reference.clone()));
                                    plan.foe = Some(Foe {
                                        id,
                                        reference: found.reference.clone(),
                                        may_live: *target_may_live,
                                    });
                                }
                                Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
                            }
                        }
                        plan.sliced = true;
                        plan.fight = Some((0, expect.clone(), false));
                        let press = reads.note(&mut log);
                        plan.before = Some(press);
                        if let (true, Some((id, _))) = (attack, &looked_up) {
                            reads.objects_at(press, [*id]);
                            plan.target = looked_up;
                        }
                        true
                    }
                    _ => false,
                };
                live.push(LiveStep {
                    line: log.lines.len(),
                    number: step.number,
                    play,
                    wait: step.wait,
                });
                plan.live = true;
                plan.sent = sent;
                if fight {
                    plan.probe = Some(reads.note(&mut log));
                    plan.alive = Some(log.bot(alive_query()));
                }
                steps.push(plan);
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                errors.push(format!("step {}: {e}", step.label().trim()));
                continue;
            }
        }
        if let Action::GiveXp { amount } = &step.action {
            // A press of its own, whose `xp` line is the step's evidence.
            reads.presses += 1;
            let presses = reads.presses;
            experience.resize(presses as usize, Vec::new());
            experience[presses as usize - 1].push(*amount);
            plan.probe = Some(presses);
            plan.experience = Some(*amount);
            plan.sent = format!("{amount} experience given at probe {presses}");
            log.key(PROBE_KEY);
            log.ticks(step.wait.unwrap_or(3));
            steps.push(plan);
            continue;
        }
        if let Action::Injure { limbs } = &step.action {
            // A press of its own, which reads the limbs after it.
            reads.presses += 1;
            let presses = reads.presses;
            injures.resize(presses as usize, 0);
            injures[presses as usize - 1] = *limbs;
            plan.probe = Some(presses);
            plan.sent = format!(
                "crippled (critter_injure) at probe {presses}: {}",
                emit::probe::limbs(*limbs)
            );
            plan.check = Some(Check::Injured { limbs: *limbs });
            log.key(PROBE_KEY);
            log.ticks(3 + step.wait.unwrap_or(0));
            steps.push(plan);
            continue;
        }
        if let Action::SetQuestStage { quest, stage, done } = &step.action {
            // The stage global by a debug record; the done bits are added
            // to their words by a press of the step's own, so that no
            // other stage's bit changes.
            match quest_stage_set(index, quest, *stage, done) {
                Ok((global, words)) => {
                    plan.debug.push(
                        log.debug(json!({"op": "set_global_var", "index": global, "value": stage})),
                    );
                    log.ticks(step.wait.unwrap_or(5));
                    let mut sent = format!(
                        "debug: MF_QUEST_{}_STAGE (GVAR {global}) = {stage}",
                        quest.to_ascii_uppercase()
                    );
                    if !words.is_empty() {
                        reads.presses += 1;
                        let presses = reads.presses;
                        if or_bits.len() < presses as usize {
                            or_bits.resize(presses as usize, Vec::new());
                        }
                        for (g, bits) in &words {
                            let _ = write!(sent, ", done bits {bits:#x} added to GVAR {g}");
                        }
                        let _ = write!(sent, " at probe {presses}");
                        or_bits[presses as usize - 1] = words;
                        plan.probe = Some(presses);
                        log.key(PROBE_KEY);
                        log.ticks(3);
                    }
                    plan.sent = sent;
                }
                Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
            }
            plan.alive = Some(log.bot(alive_query()));
            steps.push(plan);
            continue;
        }
        if let Action::SetAreaKnown { area } = &step.action {
            // A press of its own: the probe marks the area known, then
            // reads its state back (the step's check).
            match index.area(area) {
                Ok(a) => {
                    reads.presses += 1;
                    let presses = reads.presses;
                    if marks.len() < presses as usize {
                        marks.resize(presses as usize, Vec::new());
                    }
                    marks[presses as usize - 1].push(a.number);
                    reads.areas.insert(a.number);
                    plan.probe = Some(presses);
                    plan.check = Some(Check::AreaKnown {
                        area: a.number,
                        name: a.name.clone(),
                        known: true,
                    });
                    plan.sent = format!(
                        "area {} `{}` marked known at probe {presses}",
                        a.number, a.name
                    );
                    log.key(PROBE_KEY);
                    log.ticks(3);
                }
                Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
            }
            steps.push(plan);
            continue;
        }
        if let Action::EquipItem { item } | Action::UnequipItem { item } = &step.action {
            // A press of its own: the probe puts the item on or takes it
            // off, then reads its slot (the step's check) and the count.
            let on = matches!(step.action, Action::EquipItem { .. });
            match index.item_pid(item) {
                Ok(pid) => {
                    reads.presses += 1;
                    let presses = reads.presses;
                    if equips.len() < presses as usize {
                        equips.resize(presses as usize, Vec::new());
                    }
                    equips[presses as usize - 1].push(EquipSet { pid, on });
                    reads.items.insert(pid);
                    reads.equipped.insert(pid);
                    plan.probe = Some(presses);
                    plan.equip = Some((pid, on));
                    plan.sent = format!(
                        "`{item}` (PID {pid}) {} at probe {presses}",
                        if on {
                            "put on (wield_obj_critter)"
                        } else {
                            "taken off (unwield_slot)"
                        }
                    );
                    log.key(PROBE_KEY);
                    log.ticks(3 + step.wait.unwrap_or(0));
                }
                Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
            }
            steps.push(plan);
            continue;
        }
        if let Action::Kill { target } = &step.action {
            // A press of its own: the probe kills the target's entries it
            // finds on the player's map, then reads them.
            match candidates_of(index, target, &at) {
                Ok(candidates) => {
                    reads.presses += 1;
                    let presses = reads.presses;
                    let ids: Vec<u32> = candidates
                        .iter()
                        .filter(|c| c.map.eq_ignore_ascii_case(&at.map))
                        .filter_map(|c| c.id.clone().ok())
                        .collect();
                    if kills.len() < presses as usize {
                        kills.resize(presses as usize, Vec::new());
                    }
                    kills[presses as usize - 1].extend(ids.iter().copied());
                    reads.objects_at(presses, ids.iter().copied());
                    plan.probe = Some(presses);
                    plan.sent = format!(
                        "`{target}` killed (kill_critter, no death script: quests do not see it) at \
                         probe {presses}: object ids {ids:?}"
                    );
                    plan.check = Some(Check::Killed {
                        target: target.clone(),
                        candidates,
                    });
                    log.key(PROBE_KEY);
                    log.ticks(3 + step.wait.unwrap_or(0));
                }
                Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
            }
            steps.push(plan);
            continue;
        }
        if let Action::TravelArea {
            area,
            entrance,
            entrance_label,
        } = &step.action
        {
            let slot = match entrance_label {
                Some(label) => entrance_by_label(index, area, label).map(Some),
                None => Ok(*entrance),
            };
            if let Err(e) = slot.and_then(|slot| {
                travel(
                    step, area, slot, false, index, &mut at, &mut log, &mut plan, &mut reads,
                )
            }) {
                errors.push(format!("step {}: {e}", step.label().trim()));
            }
            steps.push(plan);
            continue;
        }
        if let Action::WorldClick { area } = &step.action {
            if let Err(e) = travel(
                step, area, None, true, index, &mut at, &mut log, &mut plan, &mut reads,
            ) {
                errors.push(format!("step {}: {e}", step.label().trim()));
            }
            steps.push(plan);
            continue;
        }
        if NEEDS_THE_WORLD.contains(&plan.kind) {
            plan.reader_before = Some(log.bot(reader_query()));
        }
        // A played walk onto an exit grid is read before and after it.
        let walked = at.played && matches!(step.action, Action::Exit { .. });
        if walked {
            reads.interface = true;
            plan.before = Some(reads.press(&mut log));
        }
        // The state a key, click, talk, attack or fight meets, read by a
        // press just before it.
        let target = match &step.action {
            Action::Talk(r) | Action::Attack { target: r, .. } => target_id(index, r, &at)
                .ok()
                .map(|(found, id)| (id, found.reference.clone())),
            _ => None,
        };
        if let Some(or) = &step.or {
            match target_id(index, or, &at) {
                Ok((found, id)) => plan.other = Some((id, found.reference.clone())),
                Err(e) => errors.push(format!("step {}: `or`: {e}", step.label().trim())),
            }
        }
        match &step.action {
            Action::Key(_) | Action::Click { .. } | Action::Walk(_) => {
                reads.interface = true;
                plan.before = Some(reads.note(&mut log));
            }
            Action::Talk(_) | Action::Attack { .. } => {
                reads.dialogue = true;
                reads.hand |= matches!(step.action, Action::Attack { .. });
                let press = reads.note(&mut log);
                if let (Action::Attack { .. }, Some((id, _))) = (&step.action, &target) {
                    reads.objects_at(press, [*id]);
                }
                plan.before = Some(press);
                plan.target = target;
            }
            Action::Fight { .. } => {
                reads.hand = true;
                plan.before = Some(reads.note(&mut log));
            }
            Action::Reader {
                label: Some(label), ..
            } => {
                if let Some(entry) = index.offered(label) {
                    reads.globals.insert(entry.global);
                    plan.before = Some(reads.note(&mut log));
                    plan.offered = Some(entry);
                }
            }
            _ => {}
        }
        let logged = log.lines.len();
        let compiled = compile_step(step, index, &mut at, &mut log, &mut plan);
        // A `command_id` is the record's line.
        plan.bots = (logged..log.lines.len())
            .filter(|n| log.lines[*n].contains(r#""kind":"bot""#))
            .map(|n| n as u64 + 1)
            .collect();
        if matches!(step.action, Action::Reader { .. }) {
            plan.open_query = Some(log.bot(reader_query()));
        }
        match compiled {
            Ok(Some(set)) => {
                reads.presses += 1;
                let presses = reads.presses;
                if sets.len() < presses as usize {
                    sets.resize(presses as usize, Vec::new());
                }
                sets[presses as usize - 1].push(set);
                plan.probe = Some(presses);
                plan.set = Some((set.skill, set.value));
                plan.sent = format!(
                    "skill {} set to {} at probe {presses}",
                    set.skill, set.value
                );
                log.key(PROBE_KEY);
                log.ticks(3);
            }
            Ok(None) => {
                // The hand an attack hits with is read when it is played.
                if let Some(line) = plan.hand {
                    live.push(LiveStep {
                        line,
                        number: step.number,
                        play: Play::Hand,
                        wait: None,
                    });
                }
                // After a fight, the map it ended on.
                if plan.fight.is_some() {
                    plan.probe = Some(reads.note(&mut log));
                }
                if walked && let (Some(before), Some(walk)) = (plan.before, plan.walk.as_mut()) {
                    walk.before = before;
                    walk.after = reads.press(&mut log);
                    plan.probe = Some(walk.after);
                }
            }
            Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
        }
        plan.alive = Some(log.bot(alive_query()));
        steps.push(plan);
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    // A last probe, so that the log's end is read too.
    reads.presses += 1;
    log.key(PROBE_KEY);
    log.ticks(10);
    probe.globals = reads.globals.into_iter().collect();
    probe.items = reads.items.into_iter().collect();
    probe.sets = sets;
    probe.experience = experience;
    probe.marks = marks;
    probe.or_bits = or_bits;
    probe.equipped = reads.equipped.into_iter().collect();
    probe.equips = equips;
    probe.kills = kills;
    // What a fight leaves him with is told on its row.
    probe.injuries = scenario.steps.iter().any(|s| {
        matches!(
            s.action,
            Action::Fight { .. }
                | Action::Attack { .. }
                | Action::Injure { .. }
                | Action::AssertInjured { .. }
        )
    });
    probe.injures = injures;
    asked.insert(at.map.to_ascii_lowercase());
    probe.areas = reads.areas.into_iter().collect();
    probe.current_area = reads.current_area;
    probe.hour = steps
        .iter()
        .any(|s| matches!(s.check, Some(Check::Hour { .. })));
    probe.objects = reads.objects;
    probe.interface = reads.interface;
    probe.dialogue = reads.dialogue;
    probe.hand = reads.hand;
    probe.counts_over = log.presses.loads;
    Ok(RunPlan {
        lines: log.lines,
        made_up: log.made_up,
        live,
        probe,
        start_map,
        maps_asked: asked.into_iter().collect(),
        steps,
        probes: reads.presses,
        debug_records: log.debug,
        elapsed_ms: log.now,
    })
}

/// The engine id of the target of a step that acts on the player's map.
fn target_id<'a>(
    index: &'a StoryIndex,
    r: &str,
    at: &Where,
) -> Result<(&'a super::index::IndexRef, u32), String> {
    let found = here_ref(index, r, at)?;
    let written = found
        .object_id
        .ok_or_else(|| format!("`{r}` has no object id in the index"))?;
    Ok((found, index.engine_id(&found.map, written, &at.first)?))
}

fn count_words(count: Count) -> String {
    count.map_or("all".to_owned(), |n| n.to_string())
}

/// A step played while the engine runs, resolved, and what it is for the
/// table; `None` for any other step.
fn play_of(step: &Step, index: &StoryIndex, at: &Where) -> Result<Option<(Play, String)>, String> {
    let item = |r: &String| {
        Ok::<_, String>(Item {
            name: r.clone(),
            pid: index.item_pid(r)?,
        })
    };
    let items = |list: &[(String, Count)]| {
        list.iter()
            .map(|(r, n)| Ok((item(r)?, *n)))
            .collect::<Result<Vec<_>, String>>()
    };
    let listed = |list: &[(Item, Count)]| {
        list.iter()
            .map(|(i, n)| format!("{} of {i}", count_words(*n)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let target = |r: &str| {
        let (found, id) = target_id(index, r, at)?;
        let words = format!(
            "`{}` (object {id}, hex {} elevation {})",
            found.reference, found.hex, found.elevation
        );
        let target = Target {
            name: found.reference.clone(),
            id,
        };
        Ok::<_, String>((found, target, words))
    };
    Ok(Some(match &step.action {
        Action::Loot {
            target: r,
            take,
            may_be_cut,
        } => {
            let (_, target, words) = target(r)?;
            let (item, what) = match take {
                Take::Everything => (None, "everything (Take All)".to_owned()),
                Take::Item { item: r, count } => {
                    let item = item(r)?;
                    let what = format!("{} of {item}", count_words(*count));
                    (Some((item, *count)), what)
                }
            };
            let play = Play::Loot {
                target,
                item,
                may_be_cut: *may_be_cut,
            };
            (play, format!("loot {words}: {what}"))
        }
        Action::Close { times, if_open } => (
            Play::Close {
                times: *times,
                if_open: *if_open,
            },
            "close the screen in front".to_owned(),
        ),
        Action::Equip { item: r, slot } => {
            let item = item(r)?;
            let sent = format!(
                "equip {item} in {}",
                slot.map_or("its slot (armour, or the active hand)", |s| s.name())
            );
            (Play::Equip { item, slot: *slot }, sent)
        }
        Action::Fight {
            max_ticks,
            wait_for_combat,
            heal,
            mode,
            ..
        } if heal.is_some() || mode.is_some() => {
            let heal = match heal {
                Some(heal) => Some((heal.below, item(&heal.with)?)),
                None => None,
            };
            let mut sent = "fight (the autoplay tactician plays the player's turns".to_owned();
            if let Some((below, item)) = &heal {
                sent.push_str(&format!(
                    "; below {below} % he uses {item} from the inventory first"
                ));
            }
            if let Some(mode) = mode {
                sent.push_str(&format!("; {} mode only", mode.name()));
            }
            sent.push(')');
            let play = Play::Fight {
                heal,
                mode: mode.map(|m| (m, index.one_mode.clone())),
                opening: None,
                // The engine's own defaults.
                max_ticks: max_ticks.unwrap_or(6000),
                wait_for_combat: wait_for_combat.unwrap_or(300),
            };
            (play, sent)
        }
        Action::Attack {
            target: r,
            mode: AttackMode::Only { mode, hand },
            max_ticks,
            wait_for_combat,
            ..
        } => {
            let (_, target, words) = target(r)?;
            let play = Play::Fight {
                heal: None,
                mode: Some((*mode, index.one_mode.clone())),
                opening: Some(Opening {
                    target,
                    hand: *hand,
                }),
                max_ticks: max_ticks.unwrap_or(6000),
                wait_for_combat: wait_for_combat.unwrap_or(300),
            };
            (play, format!("attack {words}, then fight"))
        }
        Action::UseItem {
            item: r,
            from_hand,
            only_below,
            if_injured,
        } => {
            let item = item(r)?;
            let sent = format!(
                "use {item} from {}",
                if *from_hand {
                    "the active hand (the bar's item button)"
                } else {
                    "the inventory (its menu)"
                }
            );
            let play = Play::UseItem {
                item,
                from_hand: *from_hand,
                only_below: *only_below,
                if_injured: *if_injured,
            };
            (play, sent)
        }
        Action::Barter { buy, sell, caps } => {
            let (buy, sell) = (items(buy)?, items(sell)?);
            let caps = caps.as_ref().map(item).transpose()?;
            let mut words = Vec::new();
            for (word, list) in [("buy", &buy), ("sell", &sell)] {
                if !list.is_empty() {
                    words.push(format!("{word} {}", listed(list)));
                }
            }
            let sent = format!("barter: {}", words.join("; "));
            (Play::Barter { buy, sell, caps }, sent)
        }
        Action::Skill {
            skill,
            target: r,
            tries,
            until,
            ..
        } => {
            let (found, target, words) = match r {
                Some(r) => {
                    let (found, target, words) = target(r)?;
                    (Some(found), Some(target), words)
                }
                None => (None, None, "the player".to_owned()),
            };
            let worked = match until {
                Until::Unlocked => Worked::Unlocked,
                Until::Used => Worked::Used,
                Until::Hacked => {
                    let found = found.ok_or("no terminal to hack")?;
                    let lock = index.terminal_lock(found)?;
                    Worked::Hacked {
                        unlocked: lock.unlocked,
                        attempts: lock.attempts,
                    }
                }
                Until::Global {
                    global,
                    compare,
                    value,
                } => {
                    let (name, i) = index.global(global)?;
                    Worked::Global {
                        name,
                        index: i,
                        compare: *compare,
                        value: *value,
                    }
                }
            };
            let sent = format!(
                "{} on {words}, at most {tries} times",
                super::scenario::SKILLS[*skill as usize]
            );
            (
                Play::Skill {
                    skill: *skill,
                    target,
                    tries: *tries,
                    worked,
                },
                sent,
            )
        }
        _ => return Ok(None),
    }))
}

/// An assertion, resolved; what its probe (the last press) must read.
fn check_of(step: &Step, index: &StoryIndex, at: &Where, reads: &mut Reads) -> Check {
    let press = reads.presses;
    let mut resolved = || -> Result<Check, String> {
        let globals = &mut reads.globals;
        let items = &mut reads.items;
        Ok(match &step.action {
            Action::AssertQuestStage {
                quest,
                stage,
                compare,
                done,
            } => {
                let q = index.quest(quest)?;
                let stage_global = q.stage.ok_or("no stage global")?;
                globals.insert(stage_global);
                let done = match done {
                    None => None,
                    Some(want) => {
                        let (g, bit) = q.done_bit(*stage).ok_or_else(|| {
                            format!(
                                "quest `{quest}` has no stage {stage} in the MIR's stage list ({:?})",
                                q.stages
                            )
                        })?;
                        globals.insert(g);
                        Some((g, bit, *want))
                    }
                };
                Check::QuestStage {
                    quest: quest.to_ascii_uppercase(),
                    stage_global,
                    stage: *stage,
                    compare: *compare,
                    done,
                }
            }
            Action::AssertGvar {
                global,
                value,
                compare,
                mask,
            } => {
                let (name, i) = index.global(global)?;
                globals.insert(i);
                Check::Gvar {
                    name,
                    index: i,
                    value: *value,
                    compare: *compare,
                    mask: *mask,
                }
            }
            Action::AssertMap { map } => Check::Map {
                stem: map.clone(),
                number: index
                    .map_number(map)
                    .ok_or_else(|| format!("no map `{map}` in this build"))?,
            },
            Action::AssertInventoryHas { item, count } => {
                let pid = index.item_pid(item)?;
                items.insert(pid);
                Check::Inventory {
                    item: item.clone(),
                    pid,
                    count: *count,
                }
            }
            Action::AssertMessageContains { text } => Check::Message { text: text.clone() },
            Action::AssertZeroRefusals => Check::ZeroRefusals,
            Action::AssertHour { from, to } => Check::Hour {
                from: *from,
                to: *to,
            },
            Action::AssertInjured { limbs } => Check::Injured { limbs: *limbs },
            Action::AssertVisible {
                target,
                hidden,
                near,
            } => {
                let candidates = candidates_of(index, target, at)?;
                let ids: Vec<u32> = candidates
                    .iter()
                    .filter_map(|c| c.id.clone().ok())
                    .collect();
                reads.objects_at(press, ids);
                Check::Visible {
                    target: target.clone(),
                    candidates,
                    hidden: *hidden,
                    near: *near,
                }
            }
            Action::AssertAreaKnown { area, known } => {
                let a = index.area(area)?;
                reads.areas.insert(a.number);
                Check::AreaKnown {
                    area: a.number,
                    name: a.name.clone(),
                    known: *known,
                }
            }
            Action::AssertEquipped { item, equipped } => {
                let pid = index.item_pid(item)?;
                reads.items.insert(pid);
                reads.equipped.insert(pid);
                Check::Equipped {
                    item: item.clone(),
                    pid,
                    equipped: *equipped,
                }
            }
            _ => return Err("not an assertion".to_owned()),
        })
    };
    resolved().unwrap_or_else(Check::Unresolved)
}

/// The placed entries a REF names (an original and its presence copies),
/// with the engine ids the runner predicts.
fn candidates_of(index: &StoryIndex, target: &str, at: &Where) -> Result<Vec<Candidate>, String> {
    let found = index.references_of(target);
    if found.is_empty() {
        return Err(format!(
            "`{target}` is not placed in this build (map-placements.json)"
        ));
    }
    let mut candidates = Vec::new();
    for r in found {
        let map_number = index
            .map_number(&r.map)
            .ok_or_else(|| format!("map `{}` of `{}` is not in the build", r.map, r.reference))?;
        let id = match r.object_id {
            Some(written) => index.engine_id(&r.map, written, &at.first),
            None => Err(format!("`{}` has no object id in the index", r.reference)),
        };
        candidates.push(Candidate {
            reference: r.reference.clone(),
            map: r.map.clone(),
            map_number,
            id,
            pid: r.pid,
            hex: r.hex,
            elevation: r.elevation,
            presence: r.presence_of.is_some(),
        });
    }
    Ok(candidates)
}

/// One action step; a skill setting is returned to join a probe press.
fn compile_step(
    step: &Step,
    index: &StoryIndex,
    at: &mut Where,
    log: &mut Log,
    plan: &mut StepPlan,
) -> Result<Option<SkillSet>, String> {
    let wait = |default: u32| step.wait.unwrap_or(default);
    match &step.action {
        Action::Wait => {
            log.ticks(wait(0));
            plan.sent = format!("waited {} ticks", wait(0));
        }
        Action::Teleport(place) => {
            let (hex, elevation, what) = place_hex(place, index, at, true)?;
            plan.debug.push(log.debug(json!({
                "op": "teleport_object", "object": PLAYER, "hex": hex, "elevation": elevation})));
            log.ticks(2);
            log.key("Home");
            log.ticks(wait(30));
            at.elevation = Some(elevation);
            at.hex = Some(hex);
            at.aim = None;
            plan.sent =
                format!("debug teleport of the player to hex {hex} elevation {elevation}{what}");
        }
        Action::Walk(place) => {
            let (hex, elevation, what) = place_hex(place, index, at, false)?;
            if at.elevation.is_some_and(|e| e != elevation) {
                return Err(format!(
                    "the walk's hex is on elevation {elevation}, the player on {}",
                    at.elevation.unwrap_or(0)
                ));
            }
            // A walk with no elevation named, before the plan knows the
            // player's: the one elevation whose ground or exit grids hold
            // the hex, when there is only one, orders the grids of a later
            // exit (it is not taken for the player's elevation: a lift may
            // move the player between walks).
            let named = !matches!(
                place,
                Place::Hex {
                    elevation: None,
                    ..
                }
            );
            let known = if named || at.elevation.is_some() {
                Some(elevation)
            } else {
                elevation_of(index, &at.map, hex)
            };
            log.bot(json!({"op": "walk", "hex": hex, "run": step.run}));
            plan.goal = Some(WalkGoal {
                hex,
                elevation,
                may_stop: step.may_stop,
                taken: index.taker(&at.map, elevation, hex),
            });
            log.ticks(wait(300));
            at.hex = Some(hex);
            at.aim = known.map(|e| (e, hex));
            let gait = if step.run { "run" } else { "walk" };
            plan.sent = format!("{gait} to hex {hex}{what}");
        }
        Action::Use(r) | Action::Talk(r) | Action::Look(r) | Action::Pickup(r) => {
            let (found, id) = target_id(index, r, at)?;
            let verb = match &step.action {
                Action::Use(_) => "use",
                Action::Talk(_) => "talk",
                Action::Pickup(_) => "pickup",
                _ => "look",
            };
            log.bot(json!({"op": "interact", "target": id, "verb": verb}));
            plan.command = Some(log.lines.len() as u64);
            log.ticks(wait(150));
            at.hex = None;
            at.aim = Some((found.elevation, found.hex));
            plan.sent = format!(
                "{verb} `{}` (object {id}, hex {} elevation {})",
                found.reference, found.hex, found.elevation
            );
        }
        Action::Dialogue { choice, says } => {
            let value = match choice {
                Some(c) => json!(c - 1),
                None => Value::Null,
            };
            log.bot(json!({"op": "dialogue", "choice": value}));
            log.ticks(wait(90));
            plan.sent = match choice {
                Some(c) => {
                    let says = says.as_ref().map(|s| format!(", meant: \"{s}\""));
                    format!("dialogue option {c}{}", says.unwrap_or_default())
                }
                None => ESCAPE_SENT.to_owned(),
            };
        }
        Action::Reader { entry, label } => {
            let number = match (entry, label) {
                (Some(n), None) => *n,
                (n, Some(label)) => {
                    let (reader, found) = index.reader_entry(label).or_else(|e| match n {
                        Some(n) => Ok((String::from("?"), *n)),
                        None => Err(e),
                    })?;
                    if let Some(n) = n
                        && reader != "?"
                        && *n != found
                    {
                        return Err(format!(
                            "\"{label}\" is entry {found} of reader {reader}, not {n}"
                        ));
                    }
                    found
                }
                (None, None) => return Err("a reader step needs `entry` or `label`".to_owned()),
            };
            log.bot(json!({"op": "reader_entry", "index": number - 1}));
            log.ticks(wait(60));
            plan.sent = match label {
                Some(l) => format!("reader entry {number} (\"{l}\")"),
                None => format!("reader entry {number}"),
            };
        }
        Action::Fight {
            max_ticks,
            wait_for_combat,
            expect,
            end_combat,
            target,
            target_may_live,
            // One with `heal` or `mode` is played live (`play_of`).
            heal: _,
            mode: _,
        } => {
            if let Some(target) = target {
                let (found, id) = target_id(index, target, at)?;
                plan.foe = Some(Foe {
                    id,
                    reference: found.reference.clone(),
                    may_live: *target_may_live,
                });
            }
            let mut action = json!({"op": "fight"});
            if let Some(t) = max_ticks {
                action["max_ticks"] = json!(t);
            }
            if let Some(t) = wait_for_combat {
                action["wait_for_combat"] = json!(t);
            }
            log.bot(action);
            // The engine shifts later ticks by the fight's own time.
            plan.fight = Some((log.lines.len() as u64, expect.clone(), *end_combat));
            log.ticks(wait(30));
            plan.sent = "fight (the autoplay tactician plays the player's turns)".to_owned();
            if *end_combat {
                log.key("Enter");
                log.ticks(30);
                plan.sent.push_str(", then Enter (end combat)");
            }
        }
        Action::Attack {
            target,
            // One with a `mode` is played live (`play_of`).
            mode: _,
            max_ticks,
            wait_for_combat,
            expect,
            target_may_live,
        } => {
            let (found, id) = target_id(index, target, at)?;
            plan.foe = Some(Foe {
                id,
                reference: found.reference.clone(),
                may_live: *target_may_live,
            });
            // The request a click in attack mode makes; combat begins at
            // the next ticks when the rules allow the attack.
            plan.hand = Some(log.lines.len());
            log.bot(json!({"op": "attack", "target": id, "hit_mode": HAND_MODE}));
            plan.command = Some(log.lines.len() as u64);
            log.ticks(2);
            let mut action = json!({"op": "fight"});
            if let Some(t) = max_ticks {
                action["max_ticks"] = json!(t);
            }
            if let Some(t) = wait_for_combat {
                action["wait_for_combat"] = json!(t);
            }
            log.bot(action);
            plan.fight = Some((log.lines.len() as u64, expect.clone(), false));
            log.ticks(wait(30));
            plan.sent = format!(
                "attack `{}` (object {id}, hex {} elevation {}), then fight",
                found.reference, found.hex, found.elevation
            );
        }
        Action::Key(key) => {
            log.key(key);
            log.ticks(wait(30));
            plan.sent = format!("key {key}");
        }
        Action::Click { x, y, to } => {
            log.click(*x, *y, *to);
            log.ticks(wait(30));
            plan.sent = match to {
                Some((a, b)) => format!("drag from ({x}, {y}) to ({a}, {b})"),
                None => format!("click at ({x}, {y})"),
            };
        }
        Action::GotoMap { map, place } => {
            let number = index
                .map_number(map)
                .ok_or_else(|| format!("no map `{map}` in this build"))?;
            let target = Where {
                map: map.clone(),
                elevation: None,
                first: at.first.clone(),
                front: Front::Map,
                played: at.played,
                hex: None,
                aim: None,
            };
            let mut landed = None;
            let (tile, elevation, what) = match place {
                Some(p) => {
                    let (hex, e, what) = place_hex(p, index, &target, true)?;
                    landed = Some(hex);
                    (json!(hex), e, what)
                }
                None => (Value::Null, 0, " (its default entrance)".to_owned()),
            };
            plan.debug.push(
                log.debug(json!({
                "op": "teleport_map", "map_number": number, "elevation": elevation, "tile": tile})),
            );
            log.ticks(wait(120));
            at.map = map.clone();
            at.elevation = place.as_ref().map(|_| elevation);
            at.front = Front::Map;
            at.hex = landed;
            at.aim = None;
            plan.sent = format!("debug map transition to `{map}` (map {number}){what}");
        }
        Action::Exit {
            to,
            via,
            to_elevation,
        } => {
            let prefer = match via {
                Some(r) => {
                    let found = here_ref(index, r, at)?;
                    Some((found.elevation, found.hex))
                }
                None => None,
            };
            let wanted = |x: &IndexExit| {
                let to_map = match to.as_str() {
                    // The engine: -1 opens the town map, 0 and -2 the world map.
                    "town_map" => x.to_map == -1,
                    "world_map" => x.to_map == -2 || x.to_map == 0,
                    stem => x
                        .to_stem
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(stem)),
                };
                to_map && to_elevation.is_none_or(|e| x.to_elevation == i32::from(e))
            };
            let exit = take_exit(
                index,
                at,
                log,
                plan,
                &wanted,
                prefer,
                to,
                wait(240),
                step.wait,
            )?;
            at.hex = (exit.to_stem.is_some() && exit.to_hex >= 0).then_some(exit.to_hex);
            at.aim = None;
            if let Some(stem) = &exit.to_stem {
                at.map = stem.clone();
                at.elevation = u8::try_from(exit.to_elevation).ok();
                at.front = Front::Map;
            } else if exit.to_map == -1 {
                at.front = Front::TownMap;
            } else {
                at.front = Front::WorldMap;
            }
        }
        Action::TownEntrance { label } => {
            // The hub area's entrance, else (a layer of many areas) the
            // entrance so labelled of the area whose town map the player
            // left the current map for: its marker is its position among
            // the area's marked entrances.
            let hub = index
                .town_entrances
                .iter()
                .find(|e| e.label.eq_ignore_ascii_case(label))
                .map(|e| {
                    (
                        e.index,
                        e.index,
                        e.label.clone(),
                        e.map.clone(),
                        e.elevation,
                    )
                });
            let local = || {
                index
                    .areas
                    .iter()
                    .filter(|a| {
                        a.entrances
                            .iter()
                            .any(|e| e.map.as_deref() == Some(at.map.as_str()))
                    })
                    .find_map(|a| {
                        let e = a
                            .entrances
                            .iter()
                            .find(|e| e.label.eq_ignore_ascii_case(label))?;
                        let marker = a.marker_of(e.index).ok()?;
                        Some((marker, e.index, e.label.clone(), e.map.clone(), e.elevation))
                    })
            };
            let (marker, slot, name, map, elevation) = hub.or_else(local).ok_or_else(|| {
                format!(
                    "no town map entrance \"{label}\" (the layer's data/city.txt has: {}; \
                         and no area entered from `{}` has one so labelled)",
                    index
                        .town_entrances
                        .iter()
                        .map(|e| format!("\"{}\"", e.label))
                        .collect::<Vec<_>>()
                        .join(", "),
                    at.map
                )
            })?;
            log.bot(json!({"op": "town_entrance", "index": marker}));
            log.ticks(wait(240));
            if let Some(m) = &map {
                at.map = m.clone();
            }
            at.elevation = u8::try_from(elevation).ok();
            at.front = Front::Map;
            at.hex = None;
            at.aim = None;
            plan.sent = format!("town map entrance {slot} \"{name}\" (marker {marker})");
        }
        Action::SetSkill { skill, value } => {
            let skill = skill_number(skill).ok_or_else(|| format!("no skill `{skill}`"))?;
            return Ok(Some(SkillSet {
                skill,
                value: *value,
            }));
        }
        Action::GiveItem { item, count } => {
            let pid = index.item_pid(item)?;
            plan.debug
                .push(log.debug(json!({"op": "spawn_item", "pid": pid, "quantity": count})));
            log.ticks(wait(5));
            plan.sent = format!("debug: {count} of `{item}` (PID {pid}) into the inventory");
        }
        Action::SetGlobal { global, value } => {
            let (name, i) = index.global(global)?;
            plan.debug
                .push(log.debug(json!({"op": "set_global_var", "index": i, "value": value})));
            log.ticks(wait(5));
            plan.sent = format!("debug: {name} (GVAR {i}) = {value}");
        }
        _ => return Err("an assertion compiled as an action".to_owned()),
    }
    Ok(None)
}

/// The quest's stage global, and for each done word the bits of `stage` and
/// of the stages in `also`.
fn quest_stage_set(
    index: &StoryIndex,
    quest: &str,
    stage: i32,
    also: &[i32],
) -> Result<(u32, Vec<(u32, u32)>), String> {
    let q = index.quest(quest)?;
    let global = q.stage.ok_or("no stage global")?;
    let mut words: BTreeMap<u32, u32> = BTreeMap::new();
    // The stage named may have no record (and so no bit); one in the list
    // must have.
    if let Some((g, bit)) = q.done_bit(stage) {
        *words.entry(g).or_default() |= 1 << bit;
    }
    for s in also {
        let (g, bit) = q
            .done_bit(*s)
            .ok_or_else(|| format!("`done`: quest `{quest}` has no stage {s} with a done bit"))?;
        *words.entry(g).or_default() |= 1 << bit;
    }
    Ok((global, words.into_iter().collect()))
}

/// The one elevation of `map` whose walkable ground or exit grids hold
/// `hex`; `None` when none does or several do.
fn elevation_of(index: &StoryIndex, map: &str, hex: i32) -> Option<u8> {
    let mut found = (0..=2u8).filter(|e| {
        index
            .walkable
            .get(&(map.to_ascii_lowercase(), *e))
            .or_else(|| index.walkable.get(&(map.to_owned(), *e)))
            .is_some_and(|open| open.contains(&hex))
            || index
                .exits
                .iter()
                .any(|x| x.map.eq_ignore_ascii_case(map) && x.elevation == *e && x.hex == hex)
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The ticks a walk of `distance` hexes (`None`: not known) is given: the
/// start-up, then a generous share per hex (a route is longer than the
/// straight line).
fn walk_ticks(distance: Option<i32>) -> u32 {
    match distance {
        Some(d) => (120 + 24 * u32::try_from(d.max(0)).unwrap_or(0)).min(6000),
        None => 1800,
    }
}

/// An exit grid taken in a played run: no teleport, only the agent's walk
/// (the engine's own route) onto the grid of the player's elevation that
/// is nearest where the plan last put the player, else nearest the last
/// walk or interact target; the grid.
#[allow(clippy::too_many_arguments)]
fn walk_exit<'a>(
    at: &Where,
    log: &mut Log,
    plan: &mut StepPlan,
    on_map: &[&'a IndexExit],
    prefer: Option<(u8, i32)>,
    to: &str,
    given: Option<u32>,
) -> Result<&'a IndexExit, String> {
    // The player's elevation, where the plan knows it; else the grids of
    // every elevation are candidates and the run decides (a walk that
    // does not leave the map fails).
    let here: Vec<&IndexExit> = on_map
        .iter()
        .copied()
        .filter(|x| at.elevation.is_none_or(|e| x.elevation == e))
        .collect();
    if here.is_empty() {
        let others: BTreeSet<u8> = on_map.iter().map(|x| x.elevation).collect();
        let elevation = at.elevation.map_or("?".to_owned(), |e| e.to_string());
        return Err(format!(
            "no exit grid of `{}` on the player's elevation {elevation} leads to `{to}` (a played \
             run walks, it never changes storey by teleport{})",
            at.map,
            if others.is_empty() {
                String::new()
            } else {
                format!(
                    "; grids on elevation {}",
                    others
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ));
    }
    let reference = at.hex.map(|h| (h, "the player")).or(at
        .aim
        .filter(|(e, _)| at.elevation.is_none_or(|known| known == *e))
        .map(|(_, h)| (h, "the last target")));
    // With the elevation unknown, the target's own elevation comes first.
    let storey = |x: &IndexExit| match (at.elevation, at.aim) {
        (None, Some((e, _))) => u8::from(x.elevation != e),
        _ => 0,
    };
    let distance_of = |x: &IndexExit| {
        reference.and_then(|(h, _)| vault_formats::HexGrid::lattice_distance(h, x.hex).ok())
    };
    let via = |x: &IndexExit| match prefer {
        Some((e, hex)) if e == x.elevation => {
            vault_formats::HexGrid::lattice_distance(hex, x.hex).unwrap_or(i32::MAX)
        }
        _ => 0,
    };
    let exit = here
        .iter()
        .copied()
        .min_by_key(|x| (via(x), storey(x), distance_of(x).unwrap_or(i32::MAX)))
        .ok_or_else(|| "no exit grid".to_owned())?;
    let distance = distance_of(exit);
    log.bot(json!({"op": "walk", "hex": exit.hex, "run": false}));
    plan.command = Some(log.lines.len() as u64);
    log.ticks(given.unwrap_or_else(|| walk_ticks(distance)));
    plan.walk = Some(Walk {
        before: 0,
        after: 0,
        exit_hex: exit.hex,
        to_map: exit.to_map,
        to_stem: exit.to_stem.clone(),
        to_elevation: exit.to_elevation,
    });
    plan.sent = format!(
        "walk onto the exit grid at hex {} (to map {}{}; {})",
        exit.hex,
        exit.to_map,
        exit.to_stem
            .as_deref()
            .map_or(String::new(), |s| format!(" `{s}`")),
        match (distance, reference) {
            (Some(d), Some((_, what))) => format!("{d} hexes from {what}"),
            _ => "the player's place is not known to the plan".to_owned(),
        }
    );
    Ok(exit)
}

/// The debug teleport two or three hexes from an exit grid of the current
/// map that `wanted` takes (the grids of the door at `prefer`, an elevation
/// and hex, first; a grid of another storey when the player's has none),
/// then the agent's walk onto it; the grid. In a played run only the walk
/// ([`walk_exit`]), its ticks `given` or scaled by its length.
#[allow(clippy::too_many_arguments)]
fn take_exit<'a>(
    index: &'a StoryIndex,
    at: &Where,
    log: &mut Log,
    plan: &mut StepPlan,
    wanted: &dyn Fn(&IndexExit) -> bool,
    prefer: Option<(u8, i32)>,
    to: &str,
    wait: u32,
    given: Option<u32>,
) -> Result<&'a IndexExit, String> {
    if at.played {
        let on_map: Vec<&IndexExit> = index
            .exits
            .iter()
            .filter(|x| x.map.eq_ignore_ascii_case(&at.map))
            .filter(|x| wanted(x))
            .collect();
        return walk_exit(at, log, plan, &on_map, prefer, to, given);
    }
    // The grids on the player's elevation (and on the `via` door's); when
    // there are none, those of the map's other elevations (the teleport is a
    // debug one: it reaches a storey the built map links by no stair; the
    // step's detail names the elevation).
    let on_map: Vec<&IndexExit> = index
        .exits
        .iter()
        .filter(|x| x.map.eq_ignore_ascii_case(&at.map))
        .filter(|x| wanted(x))
        .collect();
    let here: Vec<&IndexExit> = on_map
        .iter()
        .copied()
        .filter(|x| {
            at.elevation.is_none_or(|e| e == x.elevation)
                || prefer.is_some_and(|(e, _)| e == x.elevation)
        })
        .collect();
    let other_storey = here.is_empty() && !on_map.is_empty();
    let exits = if here.is_empty() { on_map } else { here };
    // With a `via` door, the grids nearest it on its elevation come first
    // (its own), then the others by their distance from it.
    let near_via = |x: &IndexExit| -> i32 {
        match prefer {
            Some((elevation, hex)) => {
                let d = vault_formats::HexGrid::lattice_distance(hex, x.hex).unwrap_or(i32::MAX);
                if x.elevation == elevation {
                    d
                } else {
                    d.saturating_add(1 << 20)
                }
            }
            None => 0,
        }
    };
    let grid_hexes: BTreeSet<(u8, i32)> = index
        .exits
        .iter()
        .filter(|x| x.map.eq_ignore_ascii_case(&at.map))
        .map(|x| (x.elevation, x.hex))
        .collect();
    // Over every grid that leads there, the best start: two or three
    // steps away first (a walk of one step right after the teleport was
    // seen not to register), on no hex a blocking object holds, and at two
    // steps with a free hex between it and the grid (an object between
    // them can turn the walk aside, short of the grid).
    // (nearness to `via`, rank, grid order, hex), the grid, the start hex.
    type Start<'x> = ((i32, i32, usize, i32), &'x IndexExit, i32);
    let mut chosen: Option<Start<'_>> = None;
    for (n, x) in exits.iter().enumerate() {
        let Some(open) = index.walkable.get(&(x.map.clone(), x.elevation)) else {
            continue;
        };
        let occupied = index.occupied.get(&(x.map.clone(), x.elevation));
        let free = |h: i32| {
            open.contains(&h)
                && !grid_hexes.contains(&(x.elevation, h))
                && !occupied.is_some_and(|o| o.contains(&h))
        };
        for &h in open {
            if !free(h) {
                continue;
            }
            let Ok(d) = vault_formats::HexGrid::lattice_distance(h, x.hex) else {
                continue;
            };
            if !(1..=3).contains(&d) {
                continue;
            }
            let between = || {
                (0..6u8)
                    .filter_map(|o| vault_formats::HexGrid::neighbor(h, o).ok().flatten())
                    .any(|m| free(m) && vault_formats::HexGrid::lattice_distance(m, x.hex) == Ok(1))
            };
            let rank = match d {
                2 if between() => 2,
                3 => 3,
                1 => 4,
                _ => 5,
            };
            let key = (near_via(x), rank, n, h);
            if chosen.as_ref().is_none_or(|(k, _, _)| key < *k) {
                chosen = Some((key, *x, h));
            }
        }
    }
    let chosen = chosen.map(|(_, x, h)| (x, h));
    let Some((exit, from)) = chosen else {
        return Err(format!(
            "no exit grid of `{}`{} leads to `{to}` with a walkable hex beside it \
             ({} exit grids there)",
            at.map,
            at.elevation
                .map_or(String::new(), |e| format!(" elevation {e}")),
            grid_hexes.len()
        ));
    };
    // How far the teleport moves the player, where the plan knows it; one
    // of more than 3 hexes, or of a length not known, is counted a shortcut.
    let jump = match (at.hex, at.elevation) {
        (Some(h), Some(e)) if e == exit.elevation => {
            vault_formats::HexGrid::lattice_distance(h, from).ok()
        }
        _ => None,
    };
    if jump.is_none_or(|d| d > 3) {
        plan.teleports.push(jump);
    }
    plan.debug.push(log.debug(json!({
        "op": "teleport_object", "object": PLAYER, "hex": from, "elevation": exit.elevation})));
    log.ticks(2);
    log.key("Home");
    log.ticks(30);
    log.bot(json!({"op": "walk", "hex": exit.hex, "run": false}));
    log.ticks(wait);
    plan.sent = format!(
        "debug teleport {} beside the exit grid at hex {} (to hex {from}{}), then walk onto it \
         (to map {}{})",
        jump.map_or("of a length not known".to_owned(), |d| format!(
            "of {d} hexes"
        )),
        exit.hex,
        if other_storey {
            format!(
                " on elevation {}: no such grid on the player's elevation",
                exit.elevation
            )
        } else {
            String::new()
        },
        exit.to_map,
        exit.to_stem
            .as_deref()
            .map_or(String::new(), |s| format!(" `{s}`"))
    );
    Ok(exit)
}

/// The slot of the entrance of `area` labelled `label` (case folded): a
/// label names the same entrance in builds that number them differently.
fn entrance_by_label(index: &StoryIndex, area: &AreaRef, label: &str) -> Result<u32, String> {
    let a = index.area(area)?;
    a.entrances
        .iter()
        .find(|e| e.label.eq_ignore_ascii_case(label))
        .map(|e| e.index as u32)
        .ok_or_else(|| {
            format!(
                "area {} \"{}\" has no entrance labelled \"{label}\" (city.txt has: {})",
                a.number,
                a.name,
                a.entrances
                    .iter()
                    .map(|e| format!("\"{}\"", e.label))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// `travel_area`: a probe of the area's known state; the way to the world
/// map a player takes from where the player is (an exit grid to the world
/// map, else to the town map, whose Town/World button is clicked); the
/// world map's travel order for the area, given again after the wait (at
/// rest in the area it enters it); the town map's marker of the entrance
/// (refused by the engine when it entered straight onto a map); a probe of
/// the map and its area.
#[allow(clippy::too_many_arguments)]
fn travel(
    step: &Step,
    area: &AreaRef,
    entrance: Option<u32>,
    click: bool,
    index: &StoryIndex,
    at: &mut Where,
    log: &mut Log,
    plan: &mut StepPlan,
    reads: &mut Reads,
) -> Result<(), String> {
    let a = index.area(area)?;
    let taken = a.entrance(entrance);
    if let (Some(slot), None) = (entrance, taken) {
        return Err(format!(
            "area {} \"{}\" has no entrance {slot} (city.txt has {})",
            a.number,
            a.name,
            a.entrances
                .iter()
                .map(|e| e.index.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let marker = match taken {
        Some(e) => Some(a.marker_of(e.index)?),
        None => None,
    };
    if at.played && at.front == Front::Map && !click {
        // A played run walks out of the map it is on, never through
        // other maps by teleport: it starts from a map with an exit grid to
        // the world map (or the town map) on the player's elevation.
        let off = index.exits.iter().any(|x| {
            x.map.eq_ignore_ascii_case(&at.map)
                && at.elevation.is_none_or(|e| x.elevation == e)
                && x.to_map <= 0
        });
        let elevation = at.elevation.map_or("?".to_owned(), |e| e.to_string());
        if !off {
            return Err(match way_out(index, &at.map) {
                Ok(way) if !way.is_empty() => format!(
                    "`travel_area` in a played run starts from a map with a world-map exit grid \
                     on the player's elevation; `{}` has none: walk out first: {} (an `exit` \
                     step for each; the last has the exit to the world map)",
                    at.map,
                    way.iter()
                        .map(|m| format!("`{m}`"))
                        .collect::<Vec<_>>()
                        .join(" then ")
                ),
                _ => {
                    let elevations: BTreeSet<u8> = index
                        .exits
                        .iter()
                        .filter(|x| x.map.eq_ignore_ascii_case(&at.map) && x.to_map <= 0)
                        .map(|x| x.elevation)
                        .collect();
                    format!(
                        "`travel_area` in a played run: no exit grid of `{}` on the player's \
                         elevation {elevation} leads to the world map or the town map{}",
                        at.map,
                        if elevations.is_empty() {
                            " (the map has none)".to_owned()
                        } else {
                            format!(
                                " (its grids to them are on elevation {})",
                                elevations
                                    .iter()
                                    .map(u8::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        }
                    )
                }
            });
        }
    }
    reads.areas.insert(a.number);
    reads.current_area = true;
    let before = reads.press(log);
    let mut words = Vec::new();
    if at.front == Front::Map && !click {
        // The player's way off the map: an exit grid to the world map,
        // else one to the town map; from a map with neither, first out
        // through its doors along the fewest exit grids to a map that has
        // one (an interior of a whole-world build leads to its exterior).
        let world = |x: &IndexExit| x.to_map == -2 || x.to_map == 0;
        let town = |x: &IndexExit| x.to_map == -1;
        for stem in way_out(index, &at.map)? {
            let next = |x: &IndexExit| {
                x.to_stem
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&stem))
            };
            let exit = take_exit(index, at, log, plan, &next, None, &stem, 300, None)?;
            words.push(plan.sent.clone());
            at.map = stem;
            at.elevation = u8::try_from(exit.to_elevation).ok();
            at.hex = (exit.to_hex >= 0).then_some(exit.to_hex);
            at.aim = None;
        }
        let exit = match take_exit(index, at, log, plan, &world, None, "world_map", 240, None) {
            Ok(exit) => exit,
            Err(_) => take_exit(
                index,
                at,
                log,
                plan,
                &town,
                None,
                "town_map or world_map",
                240,
                None,
            )?,
        };
        words.push(plan.sent.clone());
        if let Some(walk) = plan.walk.as_mut() {
            // A played walk is judged by the map (or the world map's
            // screen) a probe reads after it.
            reads.interface = true;
            walk.before = before;
            walk.after = reads.press(log);
        }
        at.front = if exit.to_map == -1 {
            Front::TownMap
        } else {
            Front::WorldMap
        };
    }
    if at.front == Front::TownMap {
        let (x, y) = TOWN_WORLD_BUTTON;
        log.push(json!({"kind": "pointer_moved", "x": x, "y": y}));
        log.ticks(2);
        for pressed in [true, false] {
            log.push(json!({"kind": "pointer_button", "button": "Left", "pressed": pressed}));
            log.ticks(2);
        }
        log.ticks(30);
        words.push("the town map's Town/World button clicked".to_owned());
    }
    log.bot(json!({"op": "travel_to", "place": a.number}));
    let first_order = log.lines.len() as u64;
    let wait = step.wait.unwrap_or(TRAVEL_WAIT);
    log.ticks(wait);
    let orders = arrival_orders(a.radius);
    for _ in 1..orders {
        log.bot(json!({"op": "travel_to", "place": a.number}));
        log.ticks(ARRIVAL_TICKS);
    }
    log.bot(json!({"op": "travel_to", "place": a.number}));
    let last_order = log.lines.len() as u64;
    log.ticks(ENTRY_TICKS);
    if click {
        // The party's marker on the circle: the click that enters.
        log.bot(json!({"op": "enter_here"}));
        log.ticks(ENTRY_TICKS);
        words.push("the party's marker clicked (enter_here)".to_owned());
    }
    words.push(format!(
        "world map: travel to area {} \"{}\", {wait} ticks, again until in it ({orders} \
         orders, {ARRIVAL_TICKS} ticks apart: entry)",
        a.number, a.name
    ));
    if let (Some(e), Some(marker)) = (taken, marker) {
        log.bot(json!({"op": "town_entrance", "index": marker}));
        log.ticks(240);
        words.push(format!(
            "town map marker {marker} (entrance {} \"{}\")",
            e.index, e.label
        ));
    }
    let after = reads.press(log);
    words.push(format!("probes {before} and {after}"));
    plan.sent = words.join("; ");
    plan.probe = Some(after);
    plan.check = Some(Check::Travel {
        area: a.number,
        name: a.name.clone(),
        entrance: taken.map(|e| TravelEntrance {
            slot: e.index,
            label: e.label.clone(),
            map: e
                .map
                .as_ref()
                .and_then(|stem| index.map_number(stem).map(|n| (stem.clone(), n))),
        }),
        before,
        after,
        orders: (first_order, last_order),
    });
    match taken.and_then(|e| e.map.clone()) {
        Some(stem) if index.map_number(&stem).is_some() => {
            at.map = stem;
            at.elevation = taken.and_then(|e| u8::try_from(e.elevation).ok());
        }
        _ => at.elevation = None,
    }
    at.front = Front::Map;
    at.hex = None;
    at.aim = None;
    Ok(())
}

/// The maps a traveller walks through, in order, from `map` to the nearest
/// map (fewest exit grids, then the index's order) with an exit grid to
/// the world map or the town map: empty when `map` has one; at most
/// [`WAY_OUT_MAX`] maps.
fn way_out(index: &StoryIndex, map: &str) -> Result<Vec<String>, String> {
    let off = |stem: &str| {
        index
            .exits
            .iter()
            .any(|x| x.map.eq_ignore_ascii_case(stem) && x.to_map <= 0)
    };
    if off(map) {
        return Ok(Vec::new());
    }
    let mut from: BTreeMap<String, String> = BTreeMap::new();
    let start = map.to_ascii_lowercase();
    let mut queue = std::collections::VecDeque::from([(start.clone(), 0usize)]);
    from.insert(start.clone(), String::new());
    while let Some((stem, depth)) = queue.pop_front() {
        if stem != start && off(&stem) {
            let mut way = vec![stem.clone()];
            let mut at = stem;
            while let Some(prev) = from.get(&at).filter(|p| **p != start) {
                way.push(prev.clone());
                at = prev.clone();
            }
            way.reverse();
            return Ok(way);
        }
        if depth >= WAY_OUT_MAX {
            continue;
        }
        for x in index
            .exits
            .iter()
            .filter(|x| x.map.eq_ignore_ascii_case(&stem))
        {
            let Some(to) = x.to_stem.as_deref().map(str::to_ascii_lowercase) else {
                continue;
            };
            if !from.contains_key(&to) {
                from.insert(to.clone(), stem.clone());
                queue.push_back((to, depth + 1));
            }
        }
    }
    Err(format!(
        "no exit grid of `{map}` leads to `town_map or world_map`, nor do the maps its exit \
         grids reach within {WAY_OUT_MAX} steps"
    ))
}

/// The most maps [`way_out`] walks through.
const WAY_OUT_MAX: usize = 4;

/// The hex and elevation a place names on the map `at` describes.
fn place_hex(
    place: &Place,
    index: &StoryIndex,
    at: &Where,
    beside: bool,
) -> Result<(i32, u8, String), String> {
    match place {
        Place::Hex { hex, elevation } => {
            let e = elevation.or(at.elevation).unwrap_or(0);
            Ok((*hex, e, String::new()))
        }
        Place::Near(r) => {
            let found = here_ref(index, r, at)?;
            let hex = if beside {
                index.beside_hex(&found.map, found.elevation, found.hex)
            } else {
                index.near_hex(&found.map, found.elevation, found.hex)
            }
            .ok_or_else(|| {
                format!(
                    "no walkable hex within 4 steps of `{r}` (hex {} elevation {} of `{}`)",
                    found.hex, found.elevation, found.map
                )
            })?;
            Ok((
                hex,
                found.elevation,
                format!(" beside `{}` (hex {})", found.reference, found.hex),
            ))
        }
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;

    /// The counts of the engine's two programs after `lines`; the load is
    /// done on the tick after its key and begins them anew.
    fn counts(lines: &[String]) -> (u32, u32) {
        let mut n = (0, 0);
        let mut loading = false;
        for line in lines {
            let r: Value = serde_json::from_str(line).expect("a record");
            if r["kind"] == "tick" && std::mem::take(&mut loading) {
                n = (0, 0);
            }
            if r["pressed"] != true {
                continue;
            }
            match r["physical_key"].as_str() {
                Some(CUE_KEY) => n.0 += 1,
                Some(PROBE_KEY | COUNT_KEY) => n.1 += 1,
                Some(LOAD_KEY) => loading = true,
                _ => {}
            }
        }
        n
    }

    #[test]
    fn after_a_load_the_probes_count_as_before_it() {
        let mut log = Log::default();
        for _ in 0..3 {
            log.key(CUE_KEY);
            log.key(PROBE_KEY);
        }
        log.key(LOAD_KEY);
        // Before the load is done nothing is pressed again.
        log.key(PROBE_KEY);
        log.ticks(5);
        log.key(CUE_KEY);
        log.key(PROBE_KEY);
        // The press the load swallowed is made up with the others.
        assert_eq!(counts(&log.lines), (4, 5));
        log.key(CUE_KEY);
        assert_eq!(counts(&log.lines), (5, 5));
        // The three of before the load are counted without their deeds; the
        // one it swallowed does its own now.
        let of = |key: &str| {
            log.lines
                .iter()
                .filter(|l| l.contains(key) && l.contains("\"pressed\":true"))
                .count()
        };
        assert_eq!((of(COUNT_KEY), of(PROBE_KEY)), (3, 6));
    }

    /// A run with live steps writes the plan's lines into a log of its own:
    /// it presses again what it pressed itself, and not the plan's as well.
    #[test]
    fn a_live_run_makes_up_the_presses_of_a_load_once() {
        let mut plan = Log::default();
        for _ in 0..3 {
            plan.key(CUE_KEY);
            plan.key(PROBE_KEY);
        }
        plan.key(LOAD_KEY);
        plan.ticks(5);
        plan.key(PROBE_KEY);
        assert_eq!(counts(&plan.lines), (3, 4));

        let mut live = Log::default();
        // Two looks of a fight the plan knows nothing of.
        live.key(CUE_KEY);
        live.key(CUE_KEY);
        for (n, line) in plan.lines.iter().enumerate() {
            live.planned(line, plan.made_up.contains(&n), 0).unwrap();
        }
        assert_eq!(counts(&live.lines), (5, 4));
    }
}

#[cfg(test)]
mod tests {
    use super::super::index::{IndexGlobal, IndexMap, IndexQuest, IndexRef};
    use super::super::scenario::FightMode;
    use super::*;

    pub(crate) fn index() -> StoryIndex {
        let mut index = StoryIndex {
            game: "fallout3".to_owned(),
            start_map: "town".to_owned(),
            maps: vec![
                IndexMap {
                    stem: "town".to_owned(),
                    number: 150,
                    file: "maps/town.map".to_owned(),
                },
                IndexMap {
                    stem: "bar".to_owned(),
                    number: 151,
                    file: "maps/bar.map".to_owned(),
                },
            ],
            ..StoryIndex::default()
        };
        index.globals.insert(
            "MF_QUEST_Q1_STAGE".to_owned(),
            IndexGlobal {
                index: 700,
                initial: 0,
            },
        );
        index.globals.insert(
            "MF_QUEST_Q1_DONE0".to_owned(),
            IndexGlobal {
                index: 701,
                initial: 0,
            },
        );
        index.quests.insert(
            "Q1".to_owned(),
            IndexQuest {
                stage: Some(700),
                flags: None,
                done: vec![701],
                pend: Vec::new(),
                stages: vec![10, 20, 40],
            },
        );
        index.references.push(IndexRef {
            reference: "a.esm:000001".to_owned(),
            editor_id: Some("Bomb".to_owned()),
            base_editor_id: None,
            map: "town".to_owned(),
            elevation: 0,
            hex: 20100,
            object_id: Some(7),
            pid: Some(0x0200_0001),
            kind: "scenery".to_owned(),
            hidden: false,
            presence_of: None,
        });
        index.walkable.insert(
            ("town".to_owned(), 0),
            [20100, 20101, 20300].into_iter().collect(),
        );
        index.items.insert("a.esm:000009".to_owned(), 41);
        index
    }

    #[test]
    fn a_scenario_compiles_to_a_log_with_probes() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "teleport", "near": "editor:Bomb"},
              {"do": "use", "target": "a.esm:000001"},
              {"do": "reader", "entry": 2},
              {"do": "assert_quest_stage", "quest": "q1", "stage": 20, "done": true},
              {"do": "assert_inventory_has", "item": "a.esm:000009"},
              {"do": "set_skill", "skill": "science", "value": 100},
              {"do": "assert_gvar", "global": "MF_QUEST_Q1_STAGE", "value": 20, "compare": "ge"},
              {"do": "assert_quest_stage", "quest": "Q9", "stage": 1}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        // Probes: one before the first two assertions, one for the skill,
        // one before the last two, one at the end.
        assert_eq!(plan.probes, 4);
        assert_eq!(plan.steps[3].probe, Some(1));
        assert_eq!(plan.steps[4].probe, Some(1));
        assert_eq!(plan.steps[5].set, Some((12, 100)));
        assert_eq!(plan.steps[6].probe, Some(3));
        assert_eq!(plan.probe.globals, vec![700, 701]);
        assert_eq!(plan.probe.items, vec![41]);
        assert_eq!(plan.probe.sets.len(), 2);
        assert!(matches!(
            plan.steps[3].check,
            Some(Check::QuestStage {
                done: Some((701, 1, true)),
                ..
            })
        ));
        assert!(matches!(plan.steps[7].check, Some(Check::Unresolved(_))));
        assert_eq!(plan.debug_records, 1);
        assert!(plan.lines.iter().any(|l| l.contains("\"op\":\"interact\"")));
        assert!(plan.lines.iter().any(|l| l.contains("\"index\":1")));
        // Deterministic.
        assert_eq!(plan, compile(&s, &index(), &[]).unwrap());
    }

    #[test]
    fn a_pickup_step_sends_the_pickup_verb() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "pickup", "target": "a.esm:000001"}]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        assert!(
            plan.lines
                .iter()
                .any(|l| l.contains("\"op\":\"interact\"") && l.contains("\"verb\":\"pickup\""))
        );
        assert!(plan.steps[0].sent.starts_with("pickup `a.esm:000001`"));
    }

    #[test]
    fn a_click_moves_the_pointer_then_presses_and_releases_the_left_button() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "click", "x": 355, "y": 185}]}"#,
        )
        .unwrap();
        assert!(!s.steps[0].action.is_shortcut());
        let plan = compile(&s, &index(), &[]).unwrap();
        let records: Vec<Value> = plan
            .lines
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|r| r["kind"] != "tick")
            .collect();
        let at = records
            .iter()
            .position(|r| r["kind"] == "pointer_moved" && r["x"] == 355.0 && r["y"] == 185.0)
            .unwrap();
        let buttons: Vec<(&str, bool)> = records[at + 1..at + 3]
            .iter()
            .map(|r| {
                (
                    r["button"].as_str().unwrap(),
                    r["pressed"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(buttons, [("Left", true), ("Left", false)]);
        assert_eq!(plan.steps[0].sent, "click at (355, 185)");
        // Off the 640x480 screen is refused when the file is read.
        for bad in [r#""x": 640, "y": 0"#, r#""x": 0, "y": 480"#, r#""x": 3"#] {
            let text = format!(r#"{{"name": "t", "steps": [{{"do": "click", {bad}}}]}}"#);
            assert!(super::super::scenario::parse(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_teleport_beside_an_object_never_lands_on_an_exit_grid() {
        use super::super::index::IndexExit;
        let mut index = index();
        let before = index.beside_hex("town", 0, 20100).expect("a hex");
        let near = index.near_hex("town", 0, 20100).expect("a hex");
        // A door's grid lies on the walkable hex the teleport chose.
        for hex in [before, near] {
            index.exits.push(IndexExit {
                map: "town".to_owned(),
                elevation: 0,
                hex,
                to_map: 151,
                to_stem: Some("bar".to_owned()),
                to_hex: 20100,
                to_elevation: 0,
            });
        }
        let after = index.beside_hex("town", 0, 20100).expect("a hex");
        assert!(after != before && after != near, "{after} is an exit grid");
        assert!(
            index
                .near_hex("town", 0, 20100)
                .is_none_or(|h| h != before && h != near)
        );
    }

    #[test]
    fn a_teleport_prefers_a_free_hex_nearby_to_a_neighbour_a_person_stands_on() {
        let mut index = index();
        let hex = 20100;
        // Every walkable neighbour holds a blocking object (a person).
        let neighbours: Vec<i32> = (0..6u8)
            .filter_map(|o| vault_formats::HexGrid::neighbor(hex, o).ok().flatten())
            .filter(|h| {
                index
                    .walkable
                    .get(&("town".to_owned(), 0))
                    .is_some_and(|w| w.contains(h))
            })
            .collect();
        assert!(!neighbours.is_empty());
        index
            .occupied
            .entry(("town".to_owned(), 0))
            .or_default()
            .extend(neighbours.iter().copied());
        // A free walkable hex two steps away.
        let far = (0..6u8)
            .filter_map(|o| {
                vault_formats::HexGrid::neighbor(neighbours[0], o)
                    .ok()
                    .flatten()
            })
            .find(|h| *h != hex && !neighbours.contains(h))
            .expect("a hex two steps away");
        index
            .walkable
            .entry(("town".to_owned(), 0))
            .or_default()
            .insert(far);
        let at = index.beside_hex("town", 0, hex).expect("a hex");
        assert!(!neighbours.contains(&at), "{at} is occupied");
        assert_eq!(Some(at), index.near_hex("town", 0, hex));
    }

    #[test]
    fn a_crippled_limb_is_read_at_every_probe() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "injure", "limbs": ["left leg", "right arm"]},
              {"do": "assert_injured", "limbs": []}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        assert_eq!(plan.probe.injures, vec![0x24]);
        assert!(plan.probe.injuries);
        assert_eq!(
            plan.steps[1].check,
            Some(Check::Injured { limbs: 0 }),
            "no limb: all whole"
        );
        for (step, says) in [
            (r#"{"do": "injure", "limbs": []}"#, "no limb"),
            (r#"{"do": "injure", "limbs": ["tail"]}"#, "left leg"),
            (r#"{"do": "assert_injured"}"#, "must be a list"),
        ] {
            let e =
                super::super::scenario::parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#))
                    .unwrap_err();
            assert!(e.to_string().contains(says), "{e}");
        }
    }

    #[test]
    fn give_xp_gives_it_at_its_own_probe() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "set_skill", "skill": "science", "value": 100},
              {"do": "give_xp", "amount": 190000}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        assert_eq!(plan.probe.experience, vec![vec![], vec![190_000]]);
        assert_eq!(plan.steps[1].probe, Some(2));
        assert_eq!(plan.steps[1].experience, Some(190_000));
    }

    #[test]
    fn a_set_stage_marks_only_the_stages_it_names() {
        let index = index();
        let (quest, q) = index.quests.iter().next().unwrap();
        let &[first, .., last] = q.stages.as_slice() else {
            panic!("the fixture's quest has two stages or more")
        };
        let bit = |s| 1u32 << q.done_bit(s).unwrap().1;
        let words = |stage, done: &[i32]| quest_stage_set(&index, quest, stage, done).unwrap().1;
        assert_eq!(words(last, &[])[0].1, bit(last), "no lower stage");
        assert_eq!(words(last, &[first])[0].1, bit(first) | bit(last));
        assert!(quest_stage_set(&index, quest, last, &[31_000]).is_err());
        let text = format!(
            r#"{{"name": "t", "steps": [{{"do": "set_quest_stage", "quest": "{quest}", "stage": {last}}}]}}"#
        );
        let s = super::super::scenario::parse(&text).unwrap();
        let plan = compile(&s, &index, &[]).unwrap();
        assert_eq!(plan.probe.or_bits, vec![words(last, &[])]);
        assert_eq!(plan.steps[0].debug.len(), 1, "the stage global alone");
    }

    #[test]
    fn set_area_known_marks_it_at_its_own_probe_and_checks_it() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "set_area_known", "area": "Far"},
              {"do": "assert_area_known", "area": 0, "known": true}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &world_index(), &[]).unwrap();
        assert_eq!(plan.probe.marks, vec![vec![0]]);
        assert_eq!(plan.steps[0].probe, Some(1));
        assert!(matches!(
            plan.steps[0].check,
            Some(Check::AreaKnown {
                area: 0,
                known: true,
                ..
            })
        ));
        assert_eq!(plan.probe.areas, vec![0]);
        assert_eq!(plan.steps[1].probe, Some(2));
    }

    #[test]
    fn an_exit_on_another_storey_is_taken_and_named() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "teleport", "hex": 20100, "elevation": 1},
              {"do": "exit", "to": "town_map"}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &world_index(), &[]).unwrap();
        assert!(
            plan.steps[1].sent.contains("on elevation 0"),
            "{}",
            plan.steps[1].sent
        );
    }

    #[test]
    fn an_asserted_map_is_where_the_next_steps_act() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "assert_map", "map": "bar"},
              {"do": "teleport", "near": "a.esm:000001"}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &world_index(), &[]).unwrap();
        assert!(plan.steps[1].sent.contains("hex"), "{}", plan.steps[1].sent);
    }

    /// The index with a world map: area 49 (two entrances, the second
    /// to `bar`) and area 0 (not known at the start), an exit grid to the
    /// town map on `town` and on `bar`, and a presence copy of the bomb on
    /// `bar`.
    fn world_index() -> StoryIndex {
        use super::super::index::{IndexArea, IndexAreaEntrance, IndexExit};
        let mut index = index();
        let entrance = |index: usize, label: &str, map: Option<&str>| IndexAreaEntrance {
            index,
            on: true,
            label: label.to_owned(),
            map: map.map(str::to_owned),
            elevation: 0,
            hex: 20100,
            marker: true,
            found: false,
        };
        index.areas = vec![
            IndexArea {
                number: 0,
                name: "Far".to_owned(),
                start_known: false,
                radius: 7,
                entrances: vec![entrance(0, "Far Gate", None)],
                marker: None,
                editor_id: None,
            },
            IndexArea {
                number: 49,
                name: "Town".to_owned(),
                start_known: true,
                radius: 7,
                entrances: vec![
                    entrance(0, "Town Square", Some("town")),
                    entrance(1, "Bar", Some("bar")),
                ],
                marker: Some("a.esm:00abcd".to_owned()),
                editor_id: Some("TownMarker".to_owned()),
            },
        ];
        for (map, hex) in [("town", 20300), ("bar", 18000)] {
            index.exits.push(IndexExit {
                map: map.to_owned(),
                elevation: 0,
                hex,
                to_map: -1,
                to_stem: None,
                to_hex: -1,
                to_elevation: 0,
            });
        }
        index
            .walkable
            .insert(("bar".to_owned(), 0), [18002, 18201].into_iter().collect());
        index.references.push(IndexRef {
            reference: "a.esm:000001@bar".to_owned(),
            map: "bar".to_owned(),
            object_id: Some(9),
            hidden: true,
            presence_of: Some("a.esm:000001".to_owned()),
            ..index.references[0].clone()
        });
        index
    }

    #[test]
    fn visibility_travel_and_area_steps_compile_to_probes_and_world_map_orders() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "assert_visible", "target": "a.esm:000001"},
              {"do": "assert_area_known", "area": "Town", "known": true},
              {"do": "travel_area", "area": "TownMarker", "entrance": 1, "wait": 50},
              {"do": "assert_visible", "target": "a.esm:000001"},
              {"do": "travel_area", "area": 0}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &world_index(), &[]).unwrap();
        // Probe 1 for the first two assertions; 2 and 3 around the travel;
        // 4 for the assertion on `bar`; 5 and 6 around the second travel; 7
        // at the end.
        assert_eq!(plan.probes, 7);
        assert_eq!(plan.steps[0].probe, Some(1));
        assert_eq!(plan.steps[1].probe, Some(1));
        let Some(Check::Visible { candidates, .. }) = &plan.steps[0].check else {
            panic!("{:?}", plan.steps[0].check);
        };
        // Both entries are checked; the probe reads both ids at press 1.
        assert_eq!(candidates.len(), 2);
        assert_eq!(plan.probe.objects[0], vec![7, 9]);
        assert!(plan.probe.needs_sfall());
        assert!(matches!(
            plan.steps[1].check,
            Some(Check::AreaKnown {
                area: 49,
                known: true,
                ..
            })
        ));
        assert!(matches!(
            &plan.steps[2].check,
            Some(Check::Travel { area: 49, before: 2, after: 3, entrance: Some(TravelEntrance { slot: 1, map: Some((stem, 151)), .. }), .. })
                if stem == "bar"
        ));
        assert_eq!(plan.steps[3].probe, Some(4));
        assert_eq!(plan.probe.areas, vec![0, 49]);
        assert!(plan.probe.current_area);
        // The way: the exit grid to the town map, the Town/World button,
        // the first travel order and the orders until in the area, the
        // town map's marker 1.
        let log = plan.lines.join("\n");
        assert!(log.contains("\"hex\":20300"), "{log}");
        assert!(log.contains("\"kind\":\"pointer_button\""));
        assert_eq!(
            log.matches("\"op\":\"travel_to\",\"place\":49").count() as u32,
            1 + arrival_orders(7)
        );
        // Enough of them that a run of misses does not read as a map that
        // does not load, whatever the circle.
        for radius in [7, 13, 20] {
            let miss = 1.0 - emit::city::arrival_share(radius);
            assert!(miss.powi(arrival_orders(radius) as i32) <= ARRIVAL_MISS);
        }
        assert!(
            log.contains("\"index\":1,\"op\":\"town_entrance\""),
            "{log}"
        );
        // After the travel the planner is on `bar`: without an exit grid
        // there, the second travel has no way off it.
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "travel_area", "area": 49, "entrance": 1},
              {"do": "travel_area", "area": 0}
            ]}"#,
        )
        .unwrap();
        let mut closed = world_index();
        closed.exits.retain(|x| x.map != "bar");
        let e = compile(&s, &closed, &[]).unwrap_err();
        assert!(e.contains("no exit grid of `bar`"), "{e}");
        // Deterministic.
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "travel_area", "area": 49}]}"#,
        )
        .unwrap();
        assert_eq!(
            compile(&s, &world_index(), &[]).unwrap(),
            compile(&s, &world_index(), &[]).unwrap()
        );
        for (step, want) in [
            (
                r#"{"do": "travel_area", "area": 7}"#,
                "not on the world map",
            ),
            (
                r#"{"do": "travel_area", "area": "Nowhere"}"#,
                "no world map area",
            ),
            (
                r#"{"do": "travel_area", "area": 49, "entrance": 5}"#,
                "no entrance 5",
            ),
        ] {
            let s =
                super::super::scenario::parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#))
                    .unwrap();
            let e = compile(&s, &world_index(), &[]).unwrap_err();
            assert!(e.contains(want), "{step}: {e}");
        }
        // An assertion's names that do not resolve fail the step, not the plan.
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "assert_visible", "target": "a.esm:00000f"},
              {"do": "assert_area_known", "area": 3, "known": true}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &world_index(), &[]).unwrap();
        assert!(matches!(plan.steps[0].check, Some(Check::Unresolved(_))));
        assert!(matches!(plan.steps[1].check, Some(Check::Unresolved(_))));
    }

    #[test]
    fn a_travel_from_an_interior_walks_out_through_its_door_first() {
        // `bar` has no grid to the town map, only its door to `town`.
        let mut index = world_index();
        index.exits.retain(|x| x.map != "bar");
        index.exits.push(IndexExit {
            map: "bar".to_owned(),
            elevation: 0,
            hex: 18000,
            to_map: 151,
            to_stem: Some("town".to_owned()),
            to_hex: 20100,
            to_elevation: 0,
        });
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "travel_area", "area": 49, "entrance": 1},
              {"do": "travel_area", "area": 49, "entrance": 0}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index, &[]).unwrap();
        let sent = &plan.steps[1].sent;
        let door = sent.find("hex 18000").expect(sent);
        let town = sent.find("hex 20300").expect(sent);
        assert!(door < town, "out of the bar, then the town's grid: {sent}");
        assert_eq!(way_out(&index, "town").unwrap(), Vec::<String>::new());
        assert_eq!(way_out(&index, "bar").unwrap(), vec!["town".to_owned()]);
    }

    fn compiled(json: &str, index: &StoryIndex) -> Result<RunPlan, String> {
        compile(&super::super::scenario::parse(json).unwrap(), index, &[])
    }

    #[test]
    fn a_played_exit_walks_onto_the_grid_and_sends_no_teleport() {
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "walk", "hex": 20700},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        assert_eq!(plan.debug_records, 0, "no debug record at all");
        assert!(
            plan.lines.iter().all(|l| !l.contains("teleport")),
            "no teleport sent"
        );
        let exit = &plan.steps[1];
        assert!(exit.debug.is_empty() && exit.teleports.is_empty());
        let walk = exit.walk.as_ref().expect("the walk is judged");
        assert_eq!((walk.exit_hex, walk.to_map), (20300, -1));
        assert!(walk.after > walk.before && exit.before == Some(walk.before));
        assert!(plan.probe.interface, "the world map's screen is read");
        let distance = vault_formats::HexGrid::lattice_distance(20700, 20300).unwrap();
        assert!(
            exit.sent
                .contains(&format!("{distance} hexes from the player"))
        );
        // The walk is given ticks by its length.
        let ticks = |plan: &RunPlan| {
            plan.lines
                .iter()
                .filter(|l| l.contains(r#""kind":"tick""#))
                .count()
        };
        let near = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "walk", "hex": 20301},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        assert!(ticks(&plan) > ticks(&near));
        assert_eq!(walk_ticks(Some(0)), 120);
        assert_eq!(walk_ticks(Some(100)), 2520);
        assert_eq!(walk_ticks(Some(10_000)), 6000);
    }

    #[test]
    fn a_walk_is_at_a_run_only_when_the_step_says_so() {
        let plan = compiled(
            r#"{"name": "t", "steps": [
              {"do": "walk", "hex": 20301},
              {"do": "walk", "hex": 20310, "run": true}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        let gaits: Vec<bool> = plan
            .lines
            .iter()
            .filter(|l| l.contains(r#""op":"walk""#))
            .map(|l| l.contains(r#""run":true"#))
            .collect();
        assert_eq!(gaits, [false, true]);
        assert_eq!(plan.steps[1].sent, "run to hex 20310");
    }

    #[test]
    fn a_played_exit_takes_the_grid_nearest_the_last_target_when_the_hex_is_unknown() {
        let mut index = world_index();
        index.exits.push(IndexExit {
            map: "town".to_owned(),
            elevation: 0,
            hex: 20190,
            to_map: -1,
            to_stem: None,
            to_hex: -1,
            to_elevation: 0,
        });
        // The bomb stands at hex 20100: the grid at 20190 is the near one.
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "use", "target": "a.esm:000001"},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &index,
        )
        .unwrap();
        let walk = plan.steps[1].walk.as_ref().unwrap();
        let bomb = index.reference("a.esm:000001", Some("town")).unwrap().hex;
        let best = [20300, 20190]
            .into_iter()
            .min_by_key(|h| vault_formats::HexGrid::lattice_distance(bomb, *h).unwrap())
            .unwrap();
        assert_eq!(walk.exit_hex, best);
        assert!(plan.steps[1].sent.contains("from the last target"));
        // With nothing known, the first grid in the index's order, and the
        // walk is given the long wait.
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [{"do": "exit", "to": "town_map"}]}"#,
            &index,
        )
        .unwrap();
        assert_eq!(plan.steps[0].walk.as_ref().unwrap().exit_hex, 20300);
        assert!(plan.steps[0].sent.contains("not known to the plan"));
    }

    #[test]
    fn an_unknown_elevation_leaves_the_grids_of_every_storey_to_the_run() {
        let grid = |elevation: u8, hex: i32| IndexExit {
            map: "town".to_owned(),
            elevation,
            hex,
            to_map: -1,
            to_stem: None,
            to_hex: -1,
            to_elevation: 0,
        };
        let exit =
            r#"{"name": "t", "no_shortcuts": true, "steps": [{"do": "exit", "to": "town_map"}]}"#;
        // Nothing known: the grids of every elevation are candidates.
        let mut index = world_index();
        index.exits.retain(|x| x.map != "town");
        index.exits.push(grid(1, 20400));
        let plan = compiled(exit, &index).expect("a grid on another storey is a candidate");
        assert_eq!(plan.steps[0].walk.as_ref().unwrap().exit_hex, 20400);
        // None on any elevation: refused.
        index.exits.retain(|x| x.map != "town");
        let err = compiled(exit, &index).unwrap_err();
        assert!(err.contains("no exit grid"), "{err}");
        // A target's own elevation comes first, the nearest grid there.
        let mut index = world_index();
        index.exits.push(grid(1, 20400));
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "use", "target": "a.esm:000001"},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &index,
        )
        .unwrap();
        assert_eq!(plan.steps[1].walk.as_ref().unwrap().exit_hex, 20300);
        // A walk to a hex only one elevation's ground holds sets the
        // elevation: the grid on that storey is the only one.
        index
            .walkable
            .insert(("town".to_owned(), 1), [30001].into_iter().collect());
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "walk", "hex": 30001},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &index,
        )
        .unwrap();
        assert_eq!(plan.steps[1].walk.as_ref().unwrap().exit_hex, 20400);
        // A hex both storeys hold says nothing: both are candidates.
        index
            .walkable
            .entry(("town".to_owned(), 0))
            .or_default()
            .insert(30001);
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "walk", "hex": 30001},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &index,
        )
        .unwrap();
        let nearest = [20300, 20400]
            .into_iter()
            .min_by_key(|h| vault_formats::HexGrid::lattice_distance(30001, *h).unwrap())
            .unwrap();
        assert_eq!(plan.steps[1].walk.as_ref().unwrap().exit_hex, nearest);
        // A travel with the elevation unknown goes by the grid of any storey.
        let travel = |steps: &str, index: &StoryIndex| {
            compiled(
                &format!(r#"{{"name": "t", "no_shortcuts": true, "steps": [{steps}]}}"#),
                index,
            )
        };
        let mut index = world_index();
        index.exits.retain(|x| x.map != "town");
        index.exits.push(grid(1, 20400));
        assert!(travel(r#"{"do": "travel_area", "area": 49}"#, &index).is_ok());
    }

    #[test]
    fn a_played_exit_never_changes_storey() {
        // The door of `town` arrives on elevation 1 of `bar`, whose only
        // grid is on elevation 0.
        let mut index = world_index();
        index.exits.push(IndexExit {
            map: "town".to_owned(),
            elevation: 0,
            hex: 20400,
            to_map: 151,
            to_stem: Some("bar".to_owned()),
            to_hex: 18100,
            to_elevation: 1,
        });
        let err = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "exit", "to": "bar"},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &index,
        )
        .unwrap_err();
        assert!(
            err.contains("elevation 1") && err.contains("grids on elevation 0"),
            "{err}"
        );
    }

    #[test]
    fn a_played_travel_starts_from_a_map_with_a_world_map_grid() {
        // `bar` has only its door to `town`.
        let mut index = world_index();
        index.exits.retain(|x| x.map != "bar");
        index.exits.push(IndexExit {
            map: "bar".to_owned(),
            elevation: 0,
            hex: 18000,
            to_map: 151,
            to_stem: Some("town".to_owned()),
            to_hex: 20100,
            to_elevation: 0,
        });
        let played = |steps: &str| {
            compiled(
                &format!(r#"{{"name": "t", "no_shortcuts": true, "steps": [{steps}]}}"#),
                &index,
            )
        };
        let start_bar = |steps: &str| {
            let mut index = index.clone();
            index.start_map = "bar".to_owned();
            compiled(
                &format!(
                    r#"{{"name": "t", "no_shortcuts": true, "start_map": "bar", "steps": [{steps}]}}"#
                ),
                &index,
            )
        };
        let err = start_bar(r#"{"do": "travel_area", "area": 49}"#).unwrap_err();
        assert!(
            err.contains("walk out first") && err.contains("`town`"),
            "{err}"
        );
        // From the town: the walk onto the grid, then the journey.
        let plan = played(r#"{"do": "travel_area", "area": 49, "entrance": 0}"#).unwrap();
        assert_eq!(plan.debug_records, 0);
        let step = &plan.steps[0];
        let walk = step.walk.as_ref().expect("the walk is judged");
        assert_eq!(walk.exit_hex, 20300);
        assert!(walk.after > walk.before && walk.after < step.probe.unwrap());
    }

    #[test]
    fn a_world_click_orders_the_journey_then_clicks_the_marker() {
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "world_click", "area": 49, "wait": 50}]}"#,
            &world_index(),
        )
        .unwrap();
        let step = &plan.steps[0];
        assert!(
            step.sent
                .contains("the party's marker clicked (enter_here)"),
            "{}",
            step.sent
        );
        assert!(
            step.walk.is_none(),
            "no walk onto an exit grid: the world map is open"
        );
        assert!(matches!(step.check, Some(Check::Travel { area: 49, .. })));
        let lines = plan.lines.join("\n");
        assert!(lines.contains("\"op\":\"enter_here\""), "{lines}");
        let travel = lines.find("\"op\":\"travel_to\"").unwrap();
        assert!(travel < lines.find("\"op\":\"enter_here\"").unwrap());
        // `on` says what a key or click is meant for, nothing else takes it.
        let ok = compiled(
            r#"{"name": "t", "steps": [{"do": "click", "x": 1, "y": 2, "on": "world_map"}]}"#,
            &world_index(),
        )
        .unwrap();
        assert!(ok.steps[0].on_world_map);
    }

    #[test]
    fn keys_clicks_talks_attacks_and_fights_are_read_by_a_press_before_them() {
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "key", "key": "Escape"},
              {"do": "click", "x": 10, "y": 20},
              {"do": "talk", "target": "a.esm:000001"},
              {"do": "attack", "target": "a.esm:000001"},
              {"do": "fight"}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        assert!(plan.probe.interface && plan.probe.dialogue);
        assert_eq!(plan.debug_records, 0);
        let before: Vec<_> = plan.steps.iter().map(|s| s.before).collect();
        assert!(before.iter().all(Option::is_some), "{before:?}");
        // One press each, in order, and none of them takes a tick.
        let presses: Vec<u32> = before.iter().map(|b| b.unwrap()).collect();
        assert!(presses.windows(2).all(|w| w[0] < w[1]));
        let at = |press: u32| {
            plan.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.contains(r#""physical_key":"F8""#) && l.contains("true"))
                .map(|(n, _)| n)
                .nth(press as usize - 1)
                .unwrap()
        };
        let key = at(presses[0]);
        assert!(
            plan.lines[key + 2].contains(r#""physical_key":"Escape""#),
            "the key follows the press at once: {}",
            plan.lines[key + 2]
        );
        // A talk and an attack know their target and their record.
        for k in [2, 3] {
            let step = &plan.steps[k];
            assert_eq!(
                step.target.as_ref().map(|t| t.1.as_str()),
                Some("a.esm:000001")
            );
            let command = step.command.expect("the agent action's record") as usize;
            assert!(plan.lines[command - 1].contains(r#""kind":"bot""#));
        }
        assert!(
            plan.lines[plan.steps[3].command.unwrap() as usize - 1].contains(r#""op":"attack""#)
        );
        assert!(
            plan.lines[plan.steps[3].command.unwrap() as usize - 1].contains(r#""hit_mode":255"#)
        );
        // The attack's press looks its target up; a fight and an attack
        // read the map again after the fight.
        let attack = &plan.steps[3];
        assert!(attack.fight.is_some() && attack.probe.is_some());
        assert!(
            plan.probe.objects[attack.before.unwrap() as usize - 1].len() == 1,
            "the target is looked up by its id"
        );
        assert!(plan.steps[4].fight.is_some() && plan.steps[4].probe > plan.steps[4].before);
        assert!(plan.steps[0].probe.is_none() && plan.steps[2].probe.is_none());
    }

    #[test]
    fn only_a_fight_that_names_a_mark_is_played_live() {
        let mut index = world_index();
        index.items.insert("a.esm:000009".to_owned(), 41);
        let of = |heal: &str| {
            compiled(
                &format!(
                    r#"{{"name": "t", "no_shortcuts": true, "steps": [
                      {{"do": "wait", "wait": 5}},
                      {{"do": "fight", "max_ticks": 900, "target": "a.esm:000001"{heal}}}
                    ]}}"#
                ),
                &index,
            )
            .unwrap()
        };
        // Without the mark: the one `fight` record, and nothing live.
        let plain = of("");
        assert!(plain.live.is_empty() && !plain.steps[1].sliced);
        let fights: Vec<_> = plain
            .lines
            .iter()
            .filter(|l| l.contains(r#""op":"fight""#) && !l.contains(r#""max_ticks":0"#))
            .collect();
        assert_eq!(fights.len(), 1);
        assert!(fights[0].contains(r#""max_ticks":900"#) && !fights[0].contains("wait_for"));
        // With it: a live step between two reads of the map, the same foe.
        let healing = of(r#", "heal_below": 50, "heal_with": "a.esm:000009""#);
        let step = &healing.steps[1];
        assert!(step.sliced && step.live && step.before < step.probe && step.alive.is_some());
        assert_eq!(step.foe, plain.steps[1].foe);
        assert!(step.foe.is_some());
        assert!(matches!(
            &healing.live[0].play,
            Play::Fight { heal: Some((50, item)), mode: None, opening: None, max_ticks: 900, wait_for_combat: 300 } if item.pid == 41
        ));
        assert_eq!(healing.debug_records, 0);
    }

    #[test]
    fn an_attack_with_a_mode_is_played_live_in_it_and_one_without_opens_with_his_hand() {
        let plan = compiled(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "attack", "target": "a.esm:000001"},
              {"do": "attack", "target": "a.esm:000001", "mode": "secondary"},
              {"do": "attack", "target": "a.esm:000001", "mode": "punch", "expect": "won"},
              {"do": "attack", "target": "a.esm:000001", "mode": "left_primary"}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        // Without: a look just before its own attack record, which holds the
        // mark until the hand is read, and the engine's fight after it.
        let first = &plan.steps[0];
        assert_eq!(plan.live.len(), 4);
        assert_eq!(plan.live[0].play, Play::Hand);
        assert!(plan.lines[plan.live[0].line].contains(r#""hit_mode":255"#));
        assert_eq!(first.hand, Some(plan.live[0].line));
        assert!(!first.live && !first.sliced && first.command.is_some());
        // With: the whole fight is his, in that mode, and no record of an
        // attack or a fight is planned that could play another.
        for (n, wanted) in [
            (1, (FightMode::Secondary, None)),
            (2, (FightMode::Punch, None)),
            (3, (FightMode::Primary, Some(0))),
        ] {
            let step = &plan.steps[n];
            assert!(step.live && step.sliced && step.hand.is_none() && step.command.is_none());
            assert!(
                step.foe.is_some() && step.target.is_some(),
                "whom he attacks"
            );
            let Play::Fight {
                mode: Some((mode, _)),
                opening: Some(opening),
                ..
            } = plan.live[n].play.clone()
            else {
                panic!("{:?}", plan.live[n].play);
            };
            assert_eq!((mode, opening.hand), wanted);
            assert_eq!(Some(opening.target.id), step.target.as_ref().map(|t| t.0));
        }
        let expected = plan.steps[2].fight.as_ref().and_then(|f| f.1.as_deref());
        assert_eq!(expected, Some("won"));
        let attacks = plan.lines.iter().filter(|l| l.contains(r#""op":"attack""#));
        assert_eq!(attacks.count(), 1);
    }

    #[test]
    fn an_attack_names_a_target_this_map_has() {
        let err = compiled(
            r#"{"name": "t", "steps": [{"do": "attack", "target": "a.esm:00ffff"}]}"#,
            &world_index(),
        )
        .unwrap_err();
        assert!(err.contains("a.esm:00ffff"), "{err}");
    }

    #[test]
    fn a_teleport_of_an_exit_is_counted_where_it_is_long_or_unknown() {
        let plan = compiled(
            r#"{"name": "t", "steps": [
              {"do": "exit", "to": "town_map"},
              {"do": "teleport", "hex": 22100},
              {"do": "exit", "to": "town_map"},
              {"do": "teleport", "hex": 20290},
              {"do": "exit", "to": "town_map"}
            ]}"#,
            &world_index(),
        )
        .unwrap();
        assert_eq!(plan.steps[0].teleports, vec![None], "from an unknown place");
        assert_eq!(plan.steps[2].teleports.len(), 1);
        assert!(plan.steps[2].teleports[0].is_some_and(|d| d > 3));
        assert!(
            plan.steps[2].sent.contains("hexes"),
            "{}",
            plan.steps[2].sent
        );
        // The last jump, as far from where the player stood as the log says.
        let landed: i32 = plan
            .lines
            .iter()
            .rfind(|l| l.contains("teleport_object"))
            .and_then(|l| serde_json::from_str::<Value>(l).ok())
            .and_then(|v| v["command"]["hex"].as_i64())
            .and_then(|h| i32::try_from(h).ok())
            .unwrap();
        let short = vault_formats::HexGrid::lattice_distance(20290, landed).unwrap() <= 3;
        assert_eq!(plan.steps[4].teleports.is_empty(), short);
    }

    #[test]
    fn a_travel_names_its_entrance_by_label() {
        let by = |entrance: &str| {
            let s = super::super::scenario::parse(&format!(
                r#"{{"name": "t", "steps": [{{"do": "travel_area", "area": 49, {entrance}}}]}}"#
            ))
            .unwrap();
            compile(&s, &world_index(), &[])
        };
        let label = by(r#""entrance_label": "bar""#).unwrap();
        let slot = by(r#""entrance": 1"#).unwrap();
        assert_eq!(label.lines, slot.lines, "the label is entrance 1");
        let e = by(r#""entrance_label": "Cellar""#).unwrap_err();
        assert!(e.contains("no entrance labelled \"Cellar\""), "{e}");
    }

    #[test]
    fn an_exit_via_a_door_takes_the_grid_nearest_it() {
        use super::super::index::IndexExit;
        // Two grids of `town` lead to `bar`: the first in the index's
        // order (20300) and one beside the door (20500).
        let mut index = index();
        for hex in [20300, 20500] {
            index.exits.push(IndexExit {
                map: "town".to_owned(),
                elevation: 0,
                hex,
                to_map: 151,
                to_stem: Some("bar".to_owned()),
                to_hex: 18000,
                to_elevation: 0,
            });
        }
        index.walkable.insert(
            ("town".to_owned(), 0),
            [20100, 20101, 20302, 20502].into_iter().collect(),
        );
        index.references.push(IndexRef {
            reference: "a.esm:000002".to_owned(),
            editor_id: Some("BarDoor".to_owned()),
            hex: 20700,
            kind: "door".to_owned(),
            ..index.references[0].clone()
        });
        let plan_of = |step: &str| {
            let s =
                super::super::scenario::parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#))
                    .unwrap();
            compile(&s, &index, &[]).unwrap()
        };
        let plain = plan_of(r#"{"do": "exit", "to": "bar"}"#);
        assert!(plain.steps[0].sent.contains("exit grid at hex 20300"));
        let via = plan_of(r#"{"do": "exit", "to": "bar", "via": "editor:BarDoor"}"#);
        assert!(
            via.steps[0].sent.contains("exit grid at hex 20500"),
            "{}",
            via.steps[0].sent
        );
    }

    #[test]
    fn a_kill_is_a_press_of_its_own_that_kills_and_reads_the_target() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "kill", "name": "PRECONDITION", "target": "editor:Bomb", "wait": 30},
              {"do": "assert_map", "map": "town"}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        assert_eq!(plan.steps[0].probe, Some(1));
        assert_eq!(plan.steps[0].kind, "kill");
        assert!(matches!(plan.steps[0].check, Some(Check::Killed { .. })));
        // The id the runner predicts for the start map's object 7.
        assert_eq!(plan.probe.kills.len(), 1);
        assert_eq!(plan.probe.kills[0].len(), 1);
        assert_eq!(plan.probe.objects[0], plan.probe.kills[0]);
        assert!(plan.probe.needs_sfall());
        assert_eq!(plan.steps[1].probe, Some(2));
    }

    #[test]
    fn an_exit_to_an_elevation_takes_a_grid_arriving_there() {
        use super::super::index::IndexExit;
        // A stair of `town` leads down (20300, first) and up (20500).
        let mut index = index();
        for (hex, to_elevation) in [(20300, 0), (20500, 2)] {
            index.exits.push(IndexExit {
                map: "town".to_owned(),
                elevation: 1,
                hex,
                to_map: 150,
                to_stem: Some("town".to_owned()),
                to_hex: 18000,
                to_elevation,
            });
        }
        index.walkable.insert(
            ("town".to_owned(), 1),
            [20100, 20101, 20302, 20502].into_iter().collect(),
        );
        let plan_of = |step: &str| {
            let s =
                super::super::scenario::parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#))
                    .unwrap();
            compile(&s, &index, &[]).unwrap()
        };
        let any = plan_of(r#"{"do": "exit", "to": "town"}"#);
        assert!(any.steps[0].sent.contains("exit grid at hex 20300"));
        let up = plan_of(r#"{"do": "exit", "to": "town", "to_elevation": 2}"#);
        assert!(
            up.steps[0].sent.contains("exit grid at hex 20500"),
            "{}",
            up.steps[0].sent
        );
    }

    #[test]
    fn a_teleport_beside_a_door_never_lands_on_its_exit_grid() {
        use super::super::index::IndexExit;
        // Every neighbour of the door is walkable; the lowest is its exit
        // grid, so the teleport takes the next.
        let door = 20300;
        let mut around: Vec<i32> = (0..6u8)
            .filter_map(|o| vault_formats::HexGrid::neighbor(door, o).ok().flatten())
            .collect();
        around.sort_unstable();
        let mut index = index();
        index
            .walkable
            .insert(("town".to_owned(), 0), around.iter().copied().collect());
        index.exits.push(IndexExit {
            map: "town".to_owned(),
            elevation: 0,
            hex: around[0],
            to_map: 151,
            to_stem: Some("bar".to_owned()),
            to_hex: 18000,
            to_elevation: 0,
        });
        index.references.push(IndexRef {
            reference: "a.esm:000002".to_owned(),
            editor_id: Some("BarDoor".to_owned()),
            hex: door,
            kind: "door".to_owned(),
            ..index.references[0].clone()
        });
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "teleport", "near": "editor:BarDoor"}]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index, &[]).unwrap();
        assert!(
            plan.steps[0]
                .sent
                .contains(&format!("to hex {} ", around[1])),
            "{}",
            plan.steps[0].sent
        );
    }

    #[test]
    fn equip_steps_take_a_press_each_and_the_slots_are_read() {
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [
              {"do": "give_item", "item": "a.esm:000009"},
              {"do": "assert_equipped", "item": "a.esm:000009", "equipped": false},
              {"do": "equip_item", "item": "a.esm:000009", "wait": 120},
              {"do": "assert_equipped", "item": "a.esm:000009"},
              {"do": "unequip_item", "item": "a.esm:000009"}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        // Probe 1 the first assertion, 2 the equip, 3 the second
        // assertion, 4 the unequip, 5 at the end.
        assert_eq!(plan.probes, 5);
        assert_eq!(plan.steps[2].probe, Some(2));
        assert_eq!(plan.steps[2].equip, Some((41, true)));
        assert_eq!(plan.steps[4].equip, Some((41, false)));
        assert_eq!(
            plan.probe.equips,
            vec![
                Vec::new(),
                vec![EquipSet { pid: 41, on: true }],
                Vec::new(),
                vec![EquipSet { pid: 41, on: false }]
            ]
        );
        assert_eq!(plan.probe.equipped, vec![41]);
        assert_eq!(plan.probe.items, vec![41]);
        assert!(plan.probe.needs_sfall(), "taking off uses unwield_slot");
        assert!(matches!(
            plan.steps[1].check,
            Some(Check::Equipped {
                pid: 41,
                equipped: false,
                ..
            })
        ));
        assert_eq!(plan.steps[3].probe, Some(3));
        // The equip's wait follows its press.
        let s2 = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "equip_item", "item": "a.esm:000009"}]}"#,
        )
        .unwrap();
        let short = compile(&s2, &index(), &[]).unwrap();
        let s3 = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "equip_item", "item": "a.esm:000009", "wait": 120}]}"#,
        )
        .unwrap();
        let long = compile(&s3, &index(), &[]).unwrap();
        assert_eq!(long.elapsed_ms - short.elapsed_ms, 120 * 16);
        // An item with no prototype stops the plan; in an assertion, the step.
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "equip_item", "item": "a.esm:000002"}]}"#,
        )
        .unwrap();
        assert!(
            compile(&s, &index(), &[])
                .unwrap_err()
                .contains("no item prototype")
        );
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "assert_equipped", "item": "a.esm:000002"}]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index(), &[]).unwrap();
        assert!(matches!(plan.steps[0].check, Some(Check::Unresolved(_))));
    }

    #[test]
    fn unresolvable_actions_stop_the_plan() {
        for (step, want) in [
            (r#"{"do": "use", "target": "a.esm:00000f"}"#, "not placed"),
            (r#"{"do": "goto_map", "map": "moon"}"#, "no map `moon`"),
            (
                r#"{"do": "give_item", "item": "a.esm:000002"}"#,
                "no item prototype",
            ),
            (
                r#"{"do": "town_entrance", "label": "X"}"#,
                "no town map entrance",
            ),
            (r#"{"do": "exit", "to": "bar"}"#, "no exit grid"),
            (r#"{"do": "reader", "label": "Nope"}"#, "no reader entry"),
        ] {
            let s =
                super::super::scenario::parse(&format!(r#"{{"name": "t", "steps": [{step}]}}"#))
                    .unwrap();
            let e = compile(&s, &index(), &[]).unwrap_err();
            assert!(e.contains(want), "{step}: {e}");
        }
    }

    #[test]
    fn a_live_step_stands_between_the_planned_lines_with_its_ids_resolved() {
        let mut index = index();
        index.readers.push(super::super::index::IndexReader {
            id: "r12-1".to_owned(),
            kind: "terminal".to_owned(),
            lock: Some(super::super::index::IndexLock {
                skill: 12,
                unlocked: 701,
                attempts: 4,
            }),
            entries: Vec::new(),
        });
        index.programs.insert(("town".to_owned(), 7), 12);
        let s = super::super::scenario::parse(
            r#"{"name": "t", "no_shortcuts": true, "steps": [
              {"do": "wait", "wait": 10},
              {"do": "loot", "target": "editor:Bomb", "item": "a.esm:000009", "count": 2},
              {"do": "wait", "wait": 10},
              {"do": "hack", "target": "editor:Bomb", "wait": 90}
            ]}"#,
        )
        .unwrap();
        let plan = compile(&s, &index, &[]).unwrap();
        let live: Vec<bool> = plan.steps.iter().map(|p| p.live).collect();
        assert_eq!(live, [false, true, false, true]);
        assert!(plan.steps[1].sent.contains("2 of `a.esm:000009`"));
        let target = Target {
            name: "a.esm:000001".to_owned(),
            id: 7,
        };
        let item = Item {
            name: "a.esm:000009".to_owned(),
            pid: 41,
        };
        assert_eq!(
            plan.live[0].play,
            Play::Loot {
                target: target.clone(),
                item: Some((item, Some(2))),
                may_be_cut: false,
            }
        );
        assert_eq!(
            (plan.live[1].number, plan.live[1].wait, &plan.live[1].play),
            (
                4,
                Some(90),
                &Play::Skill {
                    skill: 12,
                    target: Some(target),
                    tries: 5,
                    worked: Worked::Hacked {
                        unlocked: 701,
                        attempts: 4
                    }
                }
            )
        );
        assert!(plan.live[0].line < plan.live[1].line);
        // The planned log itself holds nothing of them.
        assert!(!plan.lines.iter().any(|l| l.contains("interact")));
        // What cannot be resolved is an error of the plan, not of the run.
        for (step, want) in [
            (r#"{"do": "equip", "item": "a.esm:0000ff"}"#, "a.esm:0000ff"),
            (
                r#"{"do": "pick_lock", "target": "editor:Nobody"}"#,
                "Nobody",
            ),
        ] {
            let text = format!(r#"{{"name": "t", "steps": [{step}]}}"#);
            let s = super::super::scenario::parse(&text).unwrap();
            let err = compile(&s, &index, &[]).unwrap_err();
            assert!(err.contains("step 1") && err.contains(want), "{err}");
        }
        index.readers[0].lock = None;
        let s = super::super::scenario::parse(
            r#"{"name": "t", "steps": [{"do": "hack", "target": "editor:Bomb"}]}"#,
        )
        .unwrap();
        let err = compile(&s, &index, &[]).unwrap_err();
        assert!(err.contains("no skill lock"), "{err}");
    }

    #[test]
    fn a_planned_line_written_into_a_run_log_is_renumbered_and_moved_on() {
        let mut log = Log::default();
        log.key("F6");
        let sent = log.unsent().len();
        assert!(log.unsent().is_empty(), "each line is sent once");
        let line = r#"{"command_id":1,"kind":"tick","now_ms":160}"#;
        let number = log.planned(line, false, 800).unwrap();
        assert_eq!(number as usize, sent + 1);
        let new: Value = serde_json::from_str(&log.unsent()[0]).unwrap();
        assert_eq!(
            (&new["command_id"], &new["now_ms"]),
            (&json!(number), &json!(960))
        );
        assert_eq!(log.now(), 960);
    }
}
