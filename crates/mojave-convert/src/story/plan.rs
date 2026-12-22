//! A scenario compiled against a build's story index (contracts 13.5):
//! the engine's input log (its `--replay-inputs` format: keys, ticks, the
//! autoplay agent's logged actions and debug commands), the state probe's
//! program spec, and per step what it sent and what it checks. Pure: no
//! file, no engine, so that it is tested alone.

use std::collections::{BTreeMap, BTreeSet};

use emit::probe::{EquipSet, PROBE_KEY, ProbeSpec, SkillSet};
use serde_json::{Value, json};

use super::index::{IndexExit, StoryIndex};
use super::scenario::{Action, AreaRef, Compare, Place, Scenario, Step, skill_number};

/// Ticks between the selection screen's keys (as `scripts/tb/hub.py`).
const NEW_GAME_KEY_TICKS: u32 = 100;
/// Ticks after the new game before the first step.
const NEW_GAME_SETTLE: u32 = 300;
/// The player's map object id.
const PLAYER: u32 = 1;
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
/// to a new point. A Small circle holds about one arrival in six; 30
/// orders miss it about once in 200 runs. Once another screen is in front
/// the order is refused, which leaves no line.
const ARRIVAL_ORDERS: u32 = 30;
/// Ticks between those orders: a short journey of up to 45 pixels over
/// the slowest terrain (one pixel in three iterations, two iterations a
/// 41 ms pass) and the entry's wait.
const ARRIVAL_TICKS: u32 = 200;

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
    /// The target's placed entries; the probe looks each up by id.
    Visible {
        target: String,
        candidates: Vec<Candidate>,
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
    /// For an item put on (`true`) or taken off: its PID.
    pub equip: Option<(u32, bool)>,
    /// For a fight: the log record's `command_id`, and the result wanted
    /// (`None`: the player comes out alive, `won` or `ended`), and whether
    /// the player asks to end combat after it.
    pub fight: Option<(u64, Option<String>, bool)>,
}

/// The compiled run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunPlan {
    pub lines: Vec<String>,
    pub probe: ProbeSpec,
    pub start_map: String,
    pub steps: Vec<StepPlan>,
    /// Probe presses in all.
    pub probes: u32,
    /// Debug records in all.
    pub debug_records: usize,
    /// Simulated milliseconds at the end.
    pub elapsed_ms: u64,
}

struct Log {
    lines: Vec<String>,
    now: u64,
    debug: usize,
}

impl Log {
    fn push(&mut self, mut record: Value) {
        if let Value::Object(map) = &mut record {
            let mut out = serde_json::Map::new();
            out.insert("command_id".to_owned(), json!(self.lines.len() + 1));
            out.extend(std::mem::take(map));
            record = Value::Object(out);
        }
        self.lines.push(record.to_string());
    }
    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.now += 16;
            self.push(json!({"kind": "tick", "now_ms": self.now}));
        }
    }
    fn key(&mut self, key: &str) {
        for pressed in [true, false] {
            self.push(
                json!({"kind": "key", "physical_key": key, "pressed": pressed, "repeat": false}),
            );
        }
    }
    /// A left click at a screen point: the pointer moves there, presses
    /// and releases (the engine's replay `pointer_button` records).
    fn click(&mut self, x: u32, y: u32, to: Option<(u32, u32)>) {
        self.point_at(x, y);
        self.left_button(true);
        if let Some((x, y)) = to {
            self.point_at(x, y);
        }
        self.left_button(false);
    }
    fn point_at(&mut self, x: u32, y: u32) {
        self.push(json!({"kind": "pointer_moved", "x": f64::from(x), "y": f64::from(y)}));
        self.ticks(2);
    }
    fn left_button(&mut self, pressed: bool) {
        self.push(json!({"kind": "pointer_button", "button": "Left", "pressed": pressed}));
        self.ticks(2);
    }
    fn debug(&mut self, command: Value) -> usize {
        self.push(json!({"kind": "debug", "command": command}));
        self.debug += 1;
        self.debug - 1
    }
    fn bot(&mut self, action: Value) {
        self.push(json!({"kind": "bot", "action": action}));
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
}

impl Reads {
    /// One probe press: F8, then three ticks.
    fn press(&mut self, log: &mut Log) -> u32 {
        self.presses += 1;
        log.key(PROBE_KEY);
        log.ticks(3);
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
    let mut log = Log {
        lines: Vec::new(),
        now: 0,
        debug: 0,
    };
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
    };
    let mut probe = ProbeSpec::default();
    let mut reads = Reads::default();
    let mut sets: Vec<Vec<SkillSet>> = Vec::new();
    let mut marks: Vec<Vec<u32>> = Vec::new();
    let mut equips: Vec<Vec<EquipSet>> = Vec::new();
    let mut kills: Vec<Vec<u32>> = Vec::new();
    let mut steps = Vec::new();
    let mut errors = Vec::new();
    let mut previous_assert = false;
    for step in &scenario.steps {
        let mut plan = StepPlan {
            number: step.number,
            label: step.label(),
            kind: step.action.kind(),
            sent: String::new(),
            debug: Vec::new(),
            probe: None,
            check: None,
            set: None,
            equip: None,
            fight: None,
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
                        "`{target}` killed (kill_critter) at probe {presses}: object ids {ids:?}"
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
                    step, area, slot, index, &mut at, &mut log, &mut plan, &mut reads,
                )
            }) {
                errors.push(format!("step {}: {e}", step.label().trim()));
            }
            steps.push(plan);
            continue;
        }
        match compile_step(step, index, &mut at, &mut log, &mut plan) {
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
            Ok(None) => {}
            Err(e) => errors.push(format!("step {}: {e}", step.label().trim())),
        }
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
    probe.marks = marks;
    probe.equipped = reads.equipped.into_iter().collect();
    probe.equips = equips;
    probe.kills = kills;
    probe.areas = reads.areas.into_iter().collect();
    probe.current_area = reads.current_area;
    probe.objects = reads.objects;
    Ok(RunPlan {
        lines: log.lines,
        probe,
        start_map,
        steps,
        probes: reads.presses,
        debug_records: log.debug,
        elapsed_ms: log.now,
    })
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
            Action::AssertVisible { target } => {
                let candidates = candidates_of(index, target, at)?;
                let ids: Vec<u32> = candidates
                    .iter()
                    .filter_map(|c| c.id.clone().ok())
                    .collect();
                reads.objects_at(press, ids);
                Check::Visible {
                    target: target.clone(),
                    candidates,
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
            log.bot(json!({"op": "walk", "hex": hex, "run": false}));
            log.ticks(wait(300));
            plan.sent = format!("walk to hex {hex}{what}");
        }
        Action::Use(r) | Action::Talk(r) | Action::Look(r) | Action::Pickup(r) => {
            let found = here_ref(index, r, at)?;
            let written = found
                .object_id
                .ok_or_else(|| format!("`{r}` has no object id in the index"))?;
            let id = index.engine_id(&found.map, written, &at.first)?;
            let verb = match &step.action {
                Action::Use(_) => "use",
                Action::Talk(_) => "talk",
                Action::Pickup(_) => "pickup",
                _ => "look",
            };
            log.bot(json!({"op": "interact", "target": id, "verb": verb}));
            log.ticks(wait(150));
            plan.sent = format!(
                "{verb} `{}` (object {id}, hex {} elevation {})",
                found.reference, found.hex, found.elevation
            );
        }
        Action::Dialogue(choice) => {
            let value = match choice {
                Some(c) => json!(c - 1),
                None => Value::Null,
            };
            log.bot(json!({"op": "dialogue", "choice": value}));
            log.ticks(wait(90));
            plan.sent = match choice {
                Some(c) => format!("dialogue option {c}"),
                None => "dialogue ended (Esc)".to_owned(),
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
        Action::Close { times } => {
            for _ in 0..*times {
                log.bot(json!({"op": "close_screen"}));
                log.ticks(30);
            }
            log.ticks(wait(30));
            plan.sent = format!("Esc x{times}");
        }
        Action::Fight {
            max_ticks,
            wait_for_combat,
            expect,
            end_combat,
        } => {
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
            };
            let (tile, elevation, what) = match place {
                Some(p) => {
                    let (hex, e, what) = place_hex(p, index, &target, true)?;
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
            let exit = take_exit(index, at, log, plan, &wanted, prefer, to, wait(240))?;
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
        Action::SetQuestStage { quest, stage } => {
            let q = index.quest(quest)?;
            let g = q.stage.ok_or("no stage global")?;
            plan.debug
                .push(log.debug(json!({"op": "set_global_var", "index": g, "value": stage})));
            let mut words = Vec::new();
            if !q.stages.is_empty() {
                // The done bits of every stage up to this one.
                for (k, &done) in q.done.iter().enumerate() {
                    let mut bits: i64 = 0;
                    for (position, s) in q.stages.iter().enumerate() {
                        if *s <= *stage && position / super::index::STAGE_BITS == k {
                            bits |= 1 << (position % super::index::STAGE_BITS);
                        }
                    }
                    plan.debug.push(
                        log.debug(json!({"op": "set_global_var", "index": done, "value": bits})),
                    );
                    words.push(format!("GVAR {done} = {bits}"));
                }
            }
            log.ticks(wait(5));
            plan.sent = format!(
                "debug: MF_QUEST_{}_STAGE (GVAR {g}) = {stage}{}",
                quest.to_ascii_uppercase(),
                if words.is_empty() {
                    String::new()
                } else {
                    format!(", done bits {}", words.join(", "))
                }
            );
        }
        _ => return Err("an assertion compiled as an action".to_owned()),
    }
    Ok(None)
}

/// The debug teleport two or three hexes from an exit grid of the current
/// map that `wanted` takes (the grids of the door at `prefer`, an elevation
/// and hex, first; a grid of another storey when the player's has none),
/// then the agent's walk onto it; the grid.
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
) -> Result<&'a IndexExit, String> {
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
    plan.debug.push(log.debug(json!({
        "op": "teleport_object", "object": PLAYER, "hex": from, "elevation": exit.elevation})));
    log.ticks(2);
    log.key("Home");
    log.ticks(30);
    log.bot(json!({"op": "walk", "hex": exit.hex, "run": false}));
    log.ticks(wait);
    plan.sent = format!(
        "debug teleport beside the exit grid at hex {} (to hex {from}{}), then walk onto it \
         (to map {}{})",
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
    reads.areas.insert(a.number);
    reads.current_area = true;
    let before = reads.press(log);
    let mut words = Vec::new();
    if at.front == Front::Map {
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
            let exit = take_exit(index, at, log, plan, &next, None, &stem, 300)?;
            words.push(plan.sent.clone());
            at.map = stem;
            at.elevation = u8::try_from(exit.to_elevation).ok();
        }
        let exit = match take_exit(index, at, log, plan, &world, None, "world_map", 240) {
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
            )?,
        };
        words.push(plan.sent.clone());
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
    let wait = step.wait.unwrap_or(TRAVEL_WAIT);
    log.ticks(wait);
    for _ in 1..ARRIVAL_ORDERS {
        log.bot(json!({"op": "travel_to", "place": a.number}));
        log.ticks(ARRIVAL_TICKS);
    }
    log.bot(json!({"op": "travel_to", "place": a.number}));
    log.ticks(ENTRY_TICKS);
    words.push(format!(
        "world map: travel to area {} \"{}\", {wait} ticks, again until in it ({ARRIVAL_ORDERS} \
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
    });
    match taken.and_then(|e| e.map.clone()) {
        Some(stem) if index.map_number(&stem).is_some() => {
            at.map = stem;
            at.elevation = taken.and_then(|e| u8::try_from(e.elevation).ok());
        }
        _ => at.elevation = None,
    }
    at.front = Front::Map;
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
mod tests {
    use super::super::index::{IndexGlobal, IndexMap, IndexQuest, IndexRef};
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
        };
        index.areas = vec![
            IndexArea {
                number: 0,
                name: "Far".to_owned(),
                start_known: false,
                entrances: vec![entrance(0, "Far Gate", None)],
                marker: None,
                editor_id: None,
            },
            IndexArea {
                number: 49,
                name: "Town".to_owned(),
                start_known: true,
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
            1 + ARRIVAL_ORDERS
        );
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
}
