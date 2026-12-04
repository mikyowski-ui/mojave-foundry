//! A scenario compiled against a build's story index (contracts 13.5):
//! the engine's input log (its `--replay-inputs` format: keys, ticks, the
//! autoplay agent's logged actions and debug commands), the state probe's
//! program spec, and per step what it sent and what it checks. Pure: no
//! file, no engine, so that it is tested alone.

use std::collections::BTreeSet;

use emit::probe::{PROBE_KEY, ProbeSpec, SkillSet};
use serde_json::{Value, json};

use super::index::StoryIndex;
use super::scenario::{Action, Compare, Place, Scenario, Step, skill_number};

/// Ticks between the selection screen's keys (as `scripts/tb/hub.py`).
const NEW_GAME_KEY_TICKS: u32 = 100;
/// Ticks after the new game before the first step.
const NEW_GAME_SETTLE: u32 = 300;
/// The player's map object id.
const PLAYER: u32 = 1;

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
    /// The assertion's names did not resolve: it fails with this.
    Unresolved(String),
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
    fn debug(&mut self, command: Value) -> usize {
        self.push(json!({"kind": "debug", "command": command}));
        self.debug += 1;
        self.debug - 1
    }
    fn bot(&mut self, action: Value) {
        self.push(json!({"kind": "bot", "action": action}));
    }
}

/// Where the planner believes the player is, and the map the game
/// started on.
struct Where {
    map: String,
    elevation: Option<u8>,
    first: String,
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
    };
    let mut probe = ProbeSpec::default();
    let mut globals: BTreeSet<u32> = BTreeSet::new();
    let mut items: BTreeSet<u32> = BTreeSet::new();
    let mut presses: u32 = 0;
    let mut sets: Vec<Vec<SkillSet>> = Vec::new();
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
        };
        if step.action.is_assertion() {
            // One probe for a run of assertions.
            if !previous_assert {
                presses += 1;
                log.key(PROBE_KEY);
                log.ticks(3);
            }
            plan.probe = Some(presses);
            plan.check = Some(check_of(step, index, &mut globals, &mut items));
            plan.sent = format!("read at probe {presses}");
            previous_assert = true;
            steps.push(plan);
            continue;
        }
        previous_assert = false;
        match compile_step(step, index, &mut at, &mut log, &mut plan) {
            Ok(Some(set)) => {
                presses += 1;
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
    presses += 1;
    log.key(PROBE_KEY);
    log.ticks(10);
    probe.globals = globals.into_iter().collect();
    probe.items = items.into_iter().collect();
    probe.sets = sets;
    Ok(RunPlan {
        lines: log.lines,
        probe,
        start_map,
        steps,
        probes: presses,
        debug_records: log.debug,
        elapsed_ms: log.now,
    })
}

/// An assertion, resolved; the globals and items its probe must read.
fn check_of(
    step: &Step,
    index: &StoryIndex,
    globals: &mut BTreeSet<u32>,
    items: &mut BTreeSet<u32>,
) -> Check {
    let mut resolved = || -> Result<Check, String> {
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
            _ => return Err("not an assertion".to_owned()),
        })
    };
    resolved().unwrap_or_else(Check::Unresolved)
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
        Action::Use(r) | Action::Talk(r) | Action::Look(r) => {
            let found = here_ref(index, r, at)?;
            let written = found
                .object_id
                .ok_or_else(|| format!("`{r}` has no object id in the index"))?;
            let id = index.engine_id(&found.map, written, &at.first)?;
            let verb = match &step.action {
                Action::Use(_) => "use",
                Action::Talk(_) => "talk",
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
        Action::Key(key) => {
            log.key(key);
            log.ticks(wait(30));
            plan.sent = format!("key {key}");
        }
        Action::GotoMap { map, place } => {
            let number = index
                .map_number(map)
                .ok_or_else(|| format!("no map `{map}` in this build"))?;
            let target = Where {
                map: map.clone(),
                elevation: None,
                first: at.first.clone(),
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
            plan.sent = format!("debug map transition to `{map}` (map {number}){what}");
        }
        Action::Exit { to } => {
            let wanted = |x: &super::index::IndexExit| match to.as_str() {
                // The engine: -1 opens the town map, 0 and -2 the world map.
                "town_map" => x.to_map == -1,
                "world_map" => x.to_map == -2 || x.to_map == 0,
                stem => x
                    .to_stem
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(stem)),
            };
            let exits: Vec<&super::index::IndexExit> = index
                .exits
                .iter()
                .filter(|x| x.map.eq_ignore_ascii_case(&at.map))
                .filter(|x| at.elevation.is_none_or(|e| e == x.elevation))
                .filter(|x| wanted(x))
                .collect();
            let grid_hexes: BTreeSet<(u8, i32)> = index
                .exits
                .iter()
                .filter(|x| x.map.eq_ignore_ascii_case(&at.map))
                .map(|x| (x.elevation, x.hex))
                .collect();
            let chosen = exits.iter().find_map(|x| {
                let open = index.walkable.get(&(x.map.clone(), x.elevation))?;
                let mut best: Option<(i32, i32)> = None;
                for &h in open {
                    if grid_hexes.contains(&(x.elevation, h)) {
                        continue;
                    }
                    // Two or three steps away first: a walk of one step
                    // right after the teleport was seen not to register.
                    if let Ok(d) = vault_formats::HexGrid::lattice_distance(h, x.hex)
                        && (1..=3).contains(&d)
                    {
                        let rank = if d == 1 { 4 } else { d };
                        if best.is_none_or(|b| (rank, h) < b) {
                            best = Some((rank, h));
                        }
                    }
                }
                best.map(|(_, h)| (*x, h))
            });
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
            log.ticks(wait(240));
            plan.sent = format!(
                "debug teleport beside the exit grid at hex {} (to hex {from}), then walk onto it \
                 (to map {}{})",
                exit.hex,
                exit.to_map,
                exit.to_stem
                    .as_deref()
                    .map_or(String::new(), |s| format!(" `{s}`"))
            );
            if let Some(stem) = &exit.to_stem {
                at.map = stem.clone();
                at.elevation = u8::try_from(exit.to_elevation).ok();
            }
        }
        Action::TownEntrance { label } => {
            let e = index
                .town_entrances
                .iter()
                .find(|e| e.label.eq_ignore_ascii_case(label))
                .ok_or_else(|| {
                    format!(
                        "no town map entrance \"{label}\" (the layer's data/city.txt has: {})",
                        index
                            .town_entrances
                            .iter()
                            .map(|e| format!("\"{}\"", e.label))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            log.bot(json!({"op": "town_entrance", "index": e.index}));
            log.ticks(wait(240));
            if let Some(m) = &e.map {
                at.map = m.clone();
            }
            at.elevation = u8::try_from(e.elevation).ok();
            plan.sent = format!("town map entrance {} \"{}\"", e.index, e.label);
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
