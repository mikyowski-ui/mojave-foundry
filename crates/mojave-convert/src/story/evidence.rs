//! What a run left (contracts 13.9): the engine's stderr, read into the
//! state probes' values, the debug commands' outcomes, the refusals, the
//! world diagnostics and the maps loaded, and the evaluation of every step
//! against them. Separate from the engine launch, so that it is tested on
//! synthetic evidence.

use std::collections::BTreeMap;

use emit::probe::{FLAG_HIDDEN, NO_SLOT, ProbeLine, parse_line_in};
use serde::{Deserialize, Serialize};

use super::plan::{Check, ESCAPE_SENT, NEEDS_THE_WORLD, RunPlan};
use super::scenario::FIGHT_ALIVE;

/// The layer id the probe's log lines carry.
pub const PROBE_LAYER: &str = "story-probe";

/// One probe press's values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeRead {
    /// Map number, elevation, hex of the player.
    pub map: Option<(i32, i32, i32)>,
    pub globals: BTreeMap<u32, i32>,
    pub items: BTreeMap<u32, i32>,
    pub skills: BTreeMap<u32, i32>,
    /// Skill, before, after.
    pub sets: Vec<(u32, i32, i32)>,
    /// Experience given: points before and after, level, maximum hit
    /// points.
    pub experience: Vec<(i32, i32, i32, i32)>,
    /// Area number to its known state (0 or 1).
    pub areas: BTreeMap<u32, i32>,
    /// The current map's area.
    pub area: Option<i32>,
    /// The game's time of day (`game_time_hour`: hours times 100 plus
    /// minutes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour: Option<i32>,
    /// Map object id to what the press found.
    pub objects: BTreeMap<u32, ObjectRead>,
    /// Item PID to its slot (`NO_SLOT`: neither worn nor held).
    pub equipped: BTreeMap<u32, i32>,
    /// Items put on (`on`) or taken off: PID, on, slot before, slot after.
    pub equips: Vec<(u32, bool, i32, i32)>,
    /// Objects killed: map object id, whether a placed object held it.
    pub kills: Vec<(u32, bool)>,
    /// Whether a script switched the interface off, and the game mode
    /// bits (`ui` line).
    pub interface: Option<(bool, i32)>,
    /// The open dialogue's other party (`dlg` line; 0: none).
    pub dialogue: Option<u32>,
    /// The active hand's item: its PID (0: empty) and the charges loaded
    /// (`hand` line).
    pub hand: Option<(u32, i32)>,
    /// The player's crippled limbs (`inj` line; [`emit::probe::LIMBS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limbs: Option<i32>,
    /// Its `end` line was read.
    pub complete: bool,
    /// The stderr line its `begin` stood on (from 0).
    pub line: usize,
}

/// A placed object as a probe found it (`found` false: no placed object
/// of the world holds the id).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRead {
    pub found: bool,
    pub pid: i32,
    pub flags: i32,
    pub elevation: i32,
    pub hex: i32,
}

/// Everything read from one engine run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Evidence {
    /// With simulated health: every blow on the player, and the places
    /// where one would have killed them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<Blow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obstacles: Vec<Blow>,
    /// The player's death, if the run saw it.
    #[serde(default)]
    pub died: Option<Death>,
    pub exit_code: Option<i32>,
    /// The engine printed "replay finished".
    pub finished: bool,
    /// The run was stopped for taking too long.
    pub timed_out: bool,
    pub probes: BTreeMap<u32, ProbeRead>,
    /// Each debug record's outcome, in order: refused, and the text.
    pub debug: Vec<(bool, String)>,
    /// Lines that say something was refused (not a debug command), with
    /// their stderr line.
    pub refusals: Vec<(usize, String)>,
    pub diagnostics: Vec<String>,
    /// Engine lines at error level.
    pub errors: Vec<String>,
    /// Maps loaded, in order.
    pub maps_loaded: Vec<String>,
    /// The same, each with the probe press that stood last before it in the
    /// engine's log (0: none yet); the log has no tick of its own for a
    /// load, so it is matched to the steps by the probes around it.
    #[serde(default)]
    pub map_loads: Vec<(String, u32)>,
    /// Other mod log lines (the layers' own).
    pub mod_log: Vec<String>,
    /// The engine's `fights` rows, by the fight record's `command_id`.
    pub fights: BTreeMap<u64, Fight>,
    /// How each step played live went, by its number.
    pub played: BTreeMap<usize, Played>,
    /// What the engine said of each agent action, by the record's
    /// `command_id` (`bot outcome` and `bot approach ended` lines).
    pub outcomes: BTreeMap<u64, Outcome>,
    /// The engine's `attack sequence refused` diagnostics (the figure had
    /// no art to play the attack), by the last agent action before them.
    #[serde(default)]
    pub sequence_refusals: BTreeMap<u64, String>,
    /// How many of them there were: those before a fight's outcome under its
    /// record, others under the last action before them.
    #[serde(default)]
    pub refused_attacks: BTreeMap<u64, u32>,
}

/// A blow on the player, as the probe of a run with simulated health logs
/// it before the engine applies it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blow {
    pub by: String,
    pub damage: i64,
    pub weapon: String,
    /// The player's hit points before it, and their maximum.
    pub hp: i64,
    pub max: i64,
    /// Which of the player's turns of the fight stood last (0: none yet).
    pub turn: i64,
    pub hex: i64,
    /// The map (its number; [`obstacles`] names it).
    pub map: String,
    /// The first `fight finished` record after it: the end of its step.
    pub command: u64,
}

impl Blow {
    /// `<attacker>|<damage>|<weapon>|<hp>|<max>|<turn>|<hex>|<map>`.
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.rsplitn(8, '|');
        let map = parts.next()?.to_owned();
        let mut number = || parts.next()?.parse().ok();
        let (hex, turn, max, hp) = (number()?, number()?, number()?, number()?);
        let weapon = parts.next()?.to_owned();
        let damage = parts.next()?.parse().ok()?;
        Some(Self {
            by: parts.next()?.to_owned(),
            damage,
            weapon,
            hp,
            max,
            turn,
            hex,
            map,
            command: 0,
        })
    }
}

/// What the engine said of one agent action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub op: String,
    /// Why the engine refused it (`None`: it carried it out).
    pub refused: Option<String>,
    /// How a walk or other approach ended (`arrived`, `stopped`, ...).
    pub ended: Option<String>,
    /// Where the player stood then.
    #[serde(default)]
    pub stood: Option<i32>,
    /// And on which elevation.
    #[serde(default)]
    pub storey: Option<i32>,
    /// And on which map (the engine's file name).
    #[serde(default)]
    pub map: Option<String>,
}

/// How a step played while the engine ran went (`super::play`), judged by
/// what the engine showed after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    pub ok: bool,
    /// What was done, or why it failed.
    pub detail: String,
}

impl From<Result<String, String>> for Played {
    fn from(outcome: Result<String, String>) -> Self {
        let ok = outcome.is_ok();
        let (Ok(detail) | Err(detail)) = outcome;
        Self { ok, detail }
    }
}

/// A line of the engine's stderr a live step waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveLine {
    /// A probe layer's log line, without the layer's id.
    Probe(String),
    /// The engine's answer to an agent action: its `command_id`, and why
    /// it refused it (`None`: it carried it out).
    Answered(u64, Option<String>),
    /// A fight line shows a player without hit points.
    Died,
}

/// Reads one stderr line for a live step.
pub fn live_line(line: &str) -> Option<LiveLine> {
    if !line.contains(PROBE_LAYER)
        && !line.contains("bot outcome")
        && !line.contains("fight finished")
    {
        return None;
    }
    let record: serde_json::Value = serde_json::from_str(line).ok()?;
    if death_of(&record).is_some() {
        return Some(LiveLine::Died);
    }
    let message = field(&record, "message")?;
    if let Some(text) = message.strip_prefix(PROBE_LAYER) {
        return text
            .strip_prefix(": ")
            .map(|t| LiveLine::Probe(t.to_owned()));
    }
    if message != "bot outcome" {
        return None;
    }
    let id = record["fields"]["command_id"].as_u64()?;
    let refused = (field(&record, "outcome") != Some("done"))
        .then(|| field(&record, "reason").unwrap_or("no reason").to_owned());
    Some(LiveLine::Answered(id, refused))
}

/// One `fights` row of the replay's summary line (engine `3b6bc25`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fight {
    pub result: String,
    pub ticks: u64,
    pub rounds: u64,
    pub player_hp: i64,
    pub killed: Vec<u64>,
}

/// What a step says when the player is dead.
pub const DIED: &str = "the player died";

/// The first sign of the player's death.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Death {
    /// The record whose `fight finished` line showed no hit points.
    pub command: u64,
    /// Who hit him last, by the damage hook (none: no attack did it).
    pub by: Option<String>,
}

impl Death {
    fn said(&self) -> String {
        match &self.by {
            Some(name) => format!("{DIED}, last hit by {name}"),
            None => format!("{DIED}; no attack on him was seen (trap, blast, poison or script)"),
        }
    }
}

/// The record of a `fight finished` line that shows a dead player.
fn death_of(record: &serde_json::Value) -> Option<u64> {
    let fields = record.get("fields")?;
    (fields.get("message")?.as_str()? == "fight finished"
        && fields.get("player_hp")?.as_i64()? <= 0)
        .then(|| fields.get("command_id")?.as_u64())?
}

/// The player's hit points in an engine line that says a fight finished.
pub(super) fn fight_hp(line: &str) -> Option<i64> {
    if !line.contains("fight finished") {
        return None;
    }
    let record: serde_json::Value = serde_json::from_str(line).ok()?;
    let fields = record.get("fields")?;
    (fields.get("message")?.as_str()? == "fight finished")
        .then(|| fields.get("player_hp")?.as_i64())?
}

/// Reads the `fights` rows from the engine's stdout (the replay's JSON
/// summary line; a log without a fight prints none).
pub fn fights(stdout: &str) -> BTreeMap<u64, Fight> {
    let mut out = BTreeMap::new();
    for line in stdout.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(rows) = record.get("fights").and_then(|v| v.as_array()) else {
            continue;
        };
        for row in rows {
            let Some(id) = row.get("command_id").and_then(|v| v.as_u64()) else {
                continue;
            };
            let number = |k: &str| row.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
            out.insert(
                id,
                Fight {
                    result: row
                        .get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned(),
                    ticks: number("ticks"),
                    rounds: number("rounds"),
                    player_hp: row.get("player_hp").and_then(|v| v.as_i64()).unwrap_or(0),
                    killed: row
                        .get("killed")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
                        .unwrap_or_default(),
                },
            );
        }
    }
    out
}

/// The game mode bit of the world map and town map screens.
const WORLD_MAP_MODE: i32 = 0x1;

/// A played walk onto an exit grid, judged by the two probe reads around
/// it: the map must have changed (or, for the world map and the town map,
/// their screen be open). `None` for a step without such a walk.
fn walk_row(
    step: &super::plan::StepPlan,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> Option<(Verdict, String)> {
    let walk = step.walk.as_ref()?;
    let read = |press: u32| evidence.probes.get(&press).filter(|p| p.complete);
    let (Some(from), Some(to)) = (read(walk.before), read(walk.after)) else {
        return Some((
            Verdict::Fail,
            format!(
                "{}; no probe output around the walk (probes {} and {}): the walk cannot be judged",
                step.sent, walk.before, walk.after
            ),
        ));
    };
    let (Some((from_map, from_elevation, from_hex)), Some((map, elevation, hex))) =
        (from.map, to.map)
    else {
        return Some((
            Verdict::Fail,
            format!("{}; the probes around the walk read no map", step.sent),
        ));
    };
    let name = |number: i32| {
        index
            .map_stem(number)
            .map_or_else(|| format!("map {number}"), |stem| format!("`{stem}`"))
    };
    let on_world_screen = to
        .interface
        .is_some_and(|(_, mode)| mode & WORLD_MAP_MODE != 0);
    let leaves = walk.to_stem.is_none();
    // Already on the world map's or the town map's screen (a plain walk
    // onto the grid came first): nothing is left to walk.
    if leaves
        && from
            .interface
            .is_some_and(|(_, mode)| mode & WORLD_MAP_MODE != 0)
    {
        return Some((
            Verdict::Pass,
            format!(
                "{}; the player already stands on the world map's or the town map's screen",
                step.sent
            ),
        ));
    }
    let changed = if leaves {
        on_world_screen || map != from_map
    } else if index.map_number(walk.to_stem.as_deref().unwrap_or(""))
        == u32::try_from(from_map).ok()
        && walk.to_elevation == from_elevation
    {
        // A grid back onto the same storey of the same map: the hex tells.
        hex != from_hex
    } else {
        map != from_map || elevation != from_elevation
    };
    let ended = step
        .command
        .and_then(|c| evidence.outcomes.get(&c))
        .map(|o| match (&o.refused, &o.ended) {
            (Some(why), _) => format!("; the engine refused the walk: {why}"),
            (None, Some(how)) => format!("; the engine's walk ended `{how}`"),
            _ => String::new(),
        })
        .unwrap_or_default();
    Some(if changed {
        (
            Verdict::Pass,
            format!(
                "{}; the walk left {}: now {}",
                step.sent,
                name(from_map),
                if leaves && on_world_screen {
                    "on the world map's screen".to_owned()
                } else {
                    format!("at hex {hex} elevation {elevation} of {}", name(map))
                }
            ),
        )
    } else {
        (
            Verdict::Fail,
            format!(
                "{}; the walk onto the exit grid at hex {} did not change the map: the player \
                 stands at hex {hex} elevation {elevation} of {} (it started at hex {from_hex}){ended}",
                step.sent,
                walk.exit_hex,
                name(map)
            ),
        )
    })
}

/// Ways an approach ends that are no fault.
const ENDED_WELL: [&str; 3] = ["arrived", "left_map", "dialogue"];

/// Whether a step's approach ended on the map and elevation the last one
/// before it ended on.
fn stayed_on_storey(step: &super::plan::StepPlan, evidence: &Evidence) -> bool {
    let place = |o: &Outcome| Some((o.map.clone()?, o.storey?));
    let Some(first) = step.bots.iter().min() else {
        return false;
    };
    let now = step
        .bots
        .iter()
        .filter_map(|id| evidence.outcomes.get(id))
        .find_map(place);
    let before = evidence.outcomes.range(..first);
    now.is_some() && before.rev().find_map(|(_, o)| place(o)) == now
}

/// The engine's answers to a step's `bot` records: a refusal of an order
/// that never went through, or a walk or talk that did not come to its
/// end. What the engine refused is never DONE: the one refusal that is no
/// fault (an Escape for a talk that had ended) passes, saying so.
/// [`Verdict::Done`] with a note where an approach's end is no fault;
/// `None` where there is nothing to say. Uses, looks and pickups end without a line of
/// the engine, so of them only a refusal shows.
fn engine_answer(plan: &RunPlan, at: usize, evidence: &Evidence) -> Option<(Verdict, String)> {
    let step = &plan.steps[at];
    let said: Vec<&Outcome> = step
        .bots
        .iter()
        .filter_map(|id| evidence.outcomes.get(id))
        .collect();
    // An order sent several times (travel) counts when none went through.
    for o in &said {
        let Some(why) = o.refused.as_deref() else {
            continue;
        };
        if said.iter().any(|x| x.op == o.op && x.refused.is_none()) {
            continue;
        }
        let said = format!("the engine refused the {}: {why}", o.op);
        return Some(
            if step.sent == ESCAPE_SENT && why.contains("no dialogue is open") {
                (
                    Verdict::Pass,
                    format!("the talk had already ended ({said})"),
                )
            } else if step.kind == "walk"
                && why.contains("dialogue is open")
                && in_talk_or_fight_after(plan, at, evidence) == Some("talk")
            {
                (
                    Verdict::Fail,
                    format!("{said}; somebody spoke first: the talk's steps come before this walk"),
                )
            } else {
                (Verdict::Fail, said)
            },
        );
    }
    let (how, stood, storey) = said
        .iter()
        .find_map(|o| Some((o.ended.as_deref()?, o.stood, o.storey)))?;
    if ENDED_WELL.contains(&how) || step.walk.is_some() {
        return None;
    }
    let stands = stood.map_or(String::new(), |h| format!(", the player at hex {h}"));
    if step.kind == "talk" {
        return Some(
            if in_talk_or_fight_after(plan, at, evidence) == Some("talk") {
                (
                    Verdict::Done,
                    format!("the approach ended `{how}`, a dialogue is open"),
                )
            } else {
                (
                    Verdict::Fail,
                    format!("no talk: the approach ended `{how}`{stands}"),
                )
            },
        );
    }
    let goal = step.goal.as_ref()?;
    // Stairs took him to another elevation of the same map. The plan's
    // elevation can be a guess, so where the approach before ended on this
    // very storey, he has not left it, and the walk just did not arrive.
    if storey.is_some_and(|e| e != i32::from(goal.elevation)) && !stayed_on_storey(step, evidence) {
        return Some((
            Verdict::Done,
            format!("the walk to hex {} went to another elevation", goal.hex),
        ));
    }
    let ended = format!("the walk to hex {} ended `{how}`{stands}", goal.hex);
    if goal.may_stop {
        return Some((Verdict::Done, format!("{ended} (`may_stop`)")));
    }
    if let Some(what) = in_talk_or_fight_after(plan, at, evidence) {
        return Some((Verdict::Done, format!("{ended}: a {what} broke it off")));
    }
    if let (Some(taken), Some(stood)) = (&goal.taken, stood)
        && vault_formats::HexGrid::lattice_distance(stood, goal.hex) == Ok(1)
    {
        return Some((
            Verdict::Done,
            format!("{ended}, beside the goal {taken} takes"),
        ));
    }
    // Walked again, and there.
    let again = plan.steps[at + 1..]
        .iter()
        .take_while(|s| matches!(s.kind, "walk" | "wait"))
        .find(|s| {
            s.goal.as_ref().is_some_and(|g| g.hex == goal.hex)
                && s.bots.iter().any(|id| {
                    evidence
                        .outcomes
                        .get(id)
                        .and_then(|o| o.ended.as_deref())
                        .is_some_and(|h| ENDED_WELL.contains(&h))
                })
        });
    Some(match again {
        Some(s) => (
            Verdict::Done,
            format!("{ended}; step {} brought him there", s.number),
        ),
        None if plan.steps.get(at + 1).is_some_and(|s| s.kind == "fight")
            && !rounds_fought(plan, at, evidence) =>
        {
            let storey = storey.map_or(String::new(), |e| format!(" e{e}"));
            let stood = stood.map_or("a hex not known".to_owned(), |h| format!("hex {h}"));
            (
                Verdict::Fail,
                format!("{ended}: stopped at {stood}{storey}, no fight"),
            )
        }
        None => (Verdict::Fail, ended),
    })
}

/// Whether one of the `fight` steps right after a step fought a round.
fn rounds_fought(plan: &RunPlan, at: usize, evidence: &Evidence) -> bool {
    plan.steps[at + 1..]
        .iter()
        .take_while(|s| s.kind == "fight")
        .filter_map(|s| evidence.fights.get(&s.fight.as_ref()?.0))
        .any(|f| f.rounds > 0)
}

/// Whether a dialogue or a fight is what follows a step: the next step is
/// one, or the state read before a later step shows its screen.
fn in_talk_or_fight_after(plan: &RunPlan, at: usize, evidence: &Evidence) -> Option<&'static str> {
    let step = &plan.steps[at];
    let next = plan.steps.get(at + 1);
    match next.map(|s| s.kind) {
        // A `fight` step breaks nothing off unless a round was fought.
        Some("fight") if rounds_fought(plan, at, evidence) => return Some("fight"),
        Some("attack") => return Some("fight"),
        Some("dialogue") if step.kind == "walk" => return Some("talk"),
        _ => {}
    }
    let mode = next
        .and_then(|s| s.before)
        .and_then(|p| evidence.probes.get(&p))
        .filter(|p| p.complete)
        .and_then(|p| p.interface)?
        .1;
    if mode & emit::look::mode::DIALOGUE != 0 {
        Some("talk")
    } else if mode & emit::look::mode::COMBAT != 0 {
        Some("fight")
    } else {
        None
    }
}

/// The game mode bits the map itself has (`get_game_mode`: the local map,
/// combat, the player's turn). Any other bit is a screen or a dialogue in
/// front, which takes keys and clicks of its own while a script has the
/// interface off.
const MAP_MODE_BITS: i32 = 0x2 | 0x40 | 0x800;

/// A key, click or talk judged by the state its probe press read just
/// before it; `None` where the evidence says nothing (no complete read, or
/// nothing wrong), so that the step reads as it always did.
fn step_row(
    step: &super::plan::StepPlan,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> Option<(Verdict, String)> {
    let read = evidence.probes.get(&step.before?).filter(|p| p.complete)?;
    match step.kind {
        "key" | "click" | "walk" => {
            let (disabled, mode) = read.interface?;
            // The game menu is open over the map (Escape on the map opens
            // it): the input goes into the menu, not the game. Only an
            // Escape, which closes it, is the menu's own.
            let escape = step.kind == "key"
                && ["escape", "esc"]
                    .iter()
                    .any(|k| step.sent.eq_ignore_ascii_case(&format!("key {k}")));
            // A world or town map is open (a journey ended beside its city; the
            // game mode has one bit for both): the input is meant for a
            // map, and a click here may start a trip to a terrain map instead.
            if mode & 0x1 != 0 && mode & 0x2 == 0 && !step.on_world_map {
                return Some((
                    Verdict::Fail,
                    format!(
                        "{}; a world or town map is open (game mode {mode:#x}): the step needs \
                         a map of the game, and what it sends here goes to that screen (it can open \
                         a map the scenario did not ask for); a step meant for the world map \
                         says `\"on\": \"world_map\"`",
                        step.sent
                    ),
                ));
            }
            if mode & emit::look::mode::MENU != 0 && !escape {
                return Some((
                    Verdict::Fail,
                    format!(
                        "{}; the game menu was open over the map when it was sent (game mode \
                         {mode:#x}): the input went into the menu, not the game; a step that \
                         opened it (an Escape) must be followed by one that closes it",
                        step.sent
                    ),
                ));
            }
            if step.kind == "walk" {
                return None;
            }
            // The engine's own screens (the character editor) take keys and
            // clicks while a script holds the interface off, and no game-mode
            // bit marks them: the read of the interface cannot tell a screen
            // from a plain map, so it never fails an input alone. It says so.
            (disabled && mode & !MAP_MODE_BITS == 0).then(|| {
                (
                    Verdict::Done,
                    format!(
                        "{}; the interface was switched off when it was sent, and the game \
                         mode shows no screen: cannot tell whether the game ignored it (an \
                         engine screen such as the character editor takes input then)",
                        step.sent
                    ),
                )
            })
        }
        "talk" => {
            let refused = evidence.outcomes.get(&step.command?)?.refused.as_ref()?;
            if !refused.contains("dialogue is open") {
                return None;
            }
            let with = read.dialogue.filter(|id| *id != 0)?;
            let (id, name) = step.target.as_ref()?;
            Some(if with == *id {
                (
                    Verdict::Pass,
                    format!("{}; already talking (the person began it)", step.sent),
                )
            } else if let Some((_, or)) = step.other.as_ref().filter(|(id, _)| *id == with) {
                (
                    Verdict::Pass,
                    format!("{}; already talking with `{or}` (`or`)", step.sent),
                )
            } else {
                let other = index
                    .name_of_object(with)
                    .map_or(format!("object {with}"), |n| format!("`{n}`"));
                (
                    Verdict::Fail,
                    format!(
                        "{}; refused, a dialogue is open with {other}, not with `{name}`",
                        step.sent
                    ),
                )
            })
        }
        _ => None,
    }
}

/// Whether the answer to a [`StepPlan::open_query`] or
/// [`StepPlan::reader_before`] says a reader is open: the number is one no
/// key has, so only an open reader answers with it.
fn reader_is_open(command: Option<u64>, evidence: &Evidence) -> bool {
    command
        .and_then(|c| evidence.outcomes.get(&c))
        .and_then(|o| o.refused.as_deref())
        .is_some_and(|why| why.contains("number key"))
}

/// What a `reader` step's key met: the entry it names not offered, or a
/// reader still open in front of a step that needs the world. The engine
/// takes the number key either way and says nothing.
fn reader_row(plan: &RunPlan, at: usize, evidence: &Evidence) -> Option<(Verdict, String)> {
    let step = &plan.steps[at];
    if let Some(entry) = &step.offered {
        let value = step
            .before
            .and_then(|p| evidence.probes.get(&p))
            .and_then(|p| p.globals.get(&entry.global).copied());
        match value {
            Some(v) if v < entry.min => {
                return Some((
                    Verdict::Fail,
                    format!(
                        "entry \"{}\" of reader {} is not offered: GVAR {} = {v}, it is \
                         shown from {}",
                        entry.label, entry.reader, entry.global, entry.min
                    ),
                ));
            }
            Some(_) => {}
            None => {
                return Some((
                    Verdict::Fail,
                    format!("GVAR {} of the entry was not read", entry.global),
                ));
            }
        }
    }
    if !reader_is_open(step.open_query, evidence) {
        return None;
    }
    let next = plan.steps[at + 1..]
        .iter()
        .find(|s| s.kind != "wait" && !s.kind.starts_with("assert"))?;
    NEEDS_THE_WORLD.contains(&next.kind).then(|| {
        (
            Verdict::Fail,
            format!(
                "the reader is still open and `{}` comes next: the entry was not offered \
                     or did not close it",
                next.label
            ),
        )
    })
}

/// What an attack hit with, in words, from a [`super::play::Hands`] hand
/// read (`hand;PID or -;hit mode`).
fn hand_words(read: &str, index: &super::index::StoryIndex) -> String {
    let mut parts = read.split(';');
    let hand = parts.next().unwrap_or("");
    let pid = parts.next().and_then(|p| p.parse::<u32>().ok());
    let mode = parts.next().unwrap_or("?");
    match pid {
        None => format!("with the {hand} hand empty (a punch, hit mode {mode})"),
        Some(pid) => {
            let name = index
                .items
                .iter()
                .find(|(_, p)| **p == pid)
                .map_or(String::new(), |(k, _)| format!("`{k}` "));
            format!(
                "with the {hand} hand's weapon {name}(PID {pid}), primary attack (hit mode {mode})"
            )
        }
    }
}

/// Why the engine refused an attack, in words.
fn attack_refusal(reason: &str) -> String {
    let word = reason.split([',', ' ']).next().unwrap_or("");
    let said = match word {
        "Range" => "the target is out of reach",
        "Obstructed" => "the way to the target is blocked",
        "ActionPoints" => "the player has too few action points",
        "NoAmmunition" => "the weapon has no ammunition",
        "DeadDefender" => "the target is dead",
        "CrippledArms" | "CrippledArmTwoHanded" => "the player's arms are crippled",
        _ => "",
    };
    if said.is_empty() {
        format!("the engine refused the attack: {reason}")
    } else {
        format!("the engine refused the attack ({said}): {reason}")
    }
}

/// A fight or attack step's row: the fight's own row ([`fight_row`]), but a
/// fight that left the map fails, naming the map; an attack also fails
/// where its target is absent or hidden or the engine refused it.
fn fight_step_row(
    step: &super::plan::StepPlan,
    id: u64,
    expect: Option<&str>,
    end_combat: bool,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> (Verdict, String) {
    let attack = step.kind == "attack";
    let mut lead = if attack {
        step.sent.split(", then").next().unwrap_or("").to_owned()
    } else {
        String::new()
    };
    if attack && step.hand.is_some() {
        match evidence.played.get(&step.number) {
            Some(read) if read.ok => {
                lead.push_str(", ");
                lead.push_str(&hand_words(&read.detail, index));
            }
            Some(read) => {
                return (
                    Verdict::Fail,
                    format!("{lead}: the active hand could not be read: {}", read.detail),
                );
            }
            None => {
                return (
                    Verdict::Fail,
                    format!("{lead}: the active hand was not read (the run did not get there)"),
                );
            }
        }
    }
    if attack {
        lead.push_str(": ");
    }
    let fail = |text: String| (Verdict::Fail, format!("{lead}{text}"));
    if attack {
        let before = step
            .before
            .and_then(|b| evidence.probes.get(&b))
            .filter(|p| p.complete);
        let object = step
            .target
            .as_ref()
            .and_then(|(t, _)| before.and_then(|p| p.objects.get(t)));
        match object {
            Some(o) if !o.found => {
                return fail("the target is absent: no placed object holds it on this map".into());
            }
            Some(o) if o.flags & FLAG_HIDDEN != 0 => {
                return fail("the target is hidden (not visible to the player)".into());
            }
            _ => {}
        }
        if let Some(reason) = step
            .command
            .and_then(|c| evidence.outcomes.get(&c))
            .and_then(|o| o.refused.as_deref())
        {
            return fail(attack_refusal(reason));
        }
        // The request passed, then the engine could not play the attack:
        // a refusal, not a miss.
        if let Some(said) = step
            .command
            .and_then(|c| evidence.sequence_refusals.get(&c))
        {
            return fail(format!(
                "the engine refused the attack sequence ({said}): the figure has no art to \
                 play it (a weapon put in the slot by a script, `equip_item`, shows no art \
                 until it is wielded again from the bar)"
            ));
        }
    }
    let (mut verdict, mut detail) = fight_row(id, expect, end_combat, evidence);
    // The attacks the engine refused in it, whoever made them.
    let first = step.bots.iter().copied().chain(step.command).chain([id]);
    let refused: u32 = evidence
        .refused_attacks
        .range(first.min().unwrap_or(id)..=id)
        .map(|(_, n)| n)
        .sum();
    if refused > 0 {
        detail.push_str(&format!("; refused attacks {refused}"));
    }
    // The ammunition the weapon had loaded before it and after.
    if let (Some((pid, was)), Some((_, is))) = (
        step.before
            .and_then(|b| evidence.probes.get(&b))
            .filter(|p| p.complete)
            .and_then(|p| p.hand),
        step.probe
            .and_then(|b| evidence.probes.get(&b))
            .filter(|p| p.complete)
            .and_then(|p| p.hand),
    ) && pid != 0
    {
        if attack {
            detail.push_str(&format!("; ammunition loaded: {was} before, {is} after"));
        }
        // A refused shot costs no round: with none gone, not one counted.
        if refused > 0 && was > 0 && is == was {
            verdict = Verdict::Fail;
            detail.push_str(&format!(
                "; no round of the {was} in his weapon was fired: {}",
                super::play::fight::ALL_REFUSED
            ));
        }
    }
    if let Some(limbs) = step
        .probe
        .and_then(|b| evidence.probes.get(&b))
        .filter(|p| p.complete)
        .and_then(|p| p.limbs)
        .filter(|limbs| *limbs != 0)
    {
        detail.push_str(&format!("; crippled: {}", emit::probe::limbs(limbs)));
    }
    let map_of = |press: Option<u32>| {
        evidence
            .probes
            .get(&press?)
            .filter(|p| p.complete)
            .and_then(|p| p.map)
            .map(|(map, ..)| map)
    };
    if let (Some(from), Some(to)) = (map_of(step.before), map_of(step.probe))
        && from != to
    {
        let name = index
            .map_stem(to)
            .map_or_else(|| format!("map {to}"), |stem| format!("`{stem}`"));
        return fail(format!(
            "the fight left the map: the player went to {name} (the fight ended because \
             the map changed; {detail})"
        ));
    }
    let (verdict, detail) = foe_row(step, id, expect, verdict, detail, evidence);
    (verdict, format!("{lead}{detail}"))
}

/// The row of a fight he healed himself in (`heal_below`): the engine's rows
/// of it joined, kept under the last of them, with what the looks found; its
/// record, or `None` when the engine gave no row.
pub fn join_slices(fights: &mut BTreeMap<u64, Fight>, slices: &super::play::Slices) -> Option<u64> {
    let rows: Vec<(u64, Fight)> = slices
        .rows
        .iter()
        .filter_map(|id| Some((*id, fights.get(id)?.clone())))
        .collect();
    let (id, last) = rows.last()?;
    let ended = rows
        .iter()
        .map(|(_, f)| f.result.as_str())
        .rfind(|r| !matches!(*r, "timeout" | "no_combat"));
    let result = match ended {
        // Whatever the looks say: he fell.
        _ if last.player_hp <= 0 => "died",
        _ if slices.result.is_some() => slices.result.unwrap_or_default(),
        Some(word) => word,
        None => &last.result,
    };
    let mut killed: Vec<u64> = rows.iter().flat_map(|(_, f)| f.killed.clone()).collect();
    killed.extend(&slices.killed);
    killed.sort_unstable();
    killed.dedup();
    let joined = Fight {
        result: result.to_owned(),
        ticks: u64::from(slices.ticks).max(last.ticks),
        rounds: slices.rounds,
        player_hp: last.player_hp,
        killed,
    };
    let id = *id;
    fights.insert(id, joined);
    Some(id)
}

/// The fight's row with its target's fate. The engine's `won` says only that
/// nobody hostile to the player is left: a target that fought others, or that
/// the player could not reach, may stand. It is dead when this fight or an
/// earlier one of the run killed it, whoever struck; a death between two
/// fights is in no `fights` row and reads as alive (assert the quest's stage
/// there). A fight without a target says what its `won` means. A result asked
/// for that leaves the target alive by itself is judged as it was.
fn foe_row(
    step: &super::plan::StepPlan,
    id: u64,
    expect: Option<&str>,
    verdict: Verdict,
    detail: String,
    evidence: &Evidence,
) -> (Verdict, String) {
    let Some(foe) = &step.foe else {
        let detail = match detail.strip_prefix("won: ") {
            Some(rest) => format!("won (no foe of the player left; no target named): {rest}"),
            None => detail,
        };
        return (verdict, detail);
    };
    let killed = evidence
        .fights
        .range(..=id)
        .any(|(_, f)| f.killed.contains(&u64::from(foe.id)));
    let unasked = matches!(expect, Some("died" | "timeout" | "no_combat"));
    if killed || unasked || !evidence.fights.contains_key(&id) {
        return (verdict, detail);
    }
    let (how, rest) = detail.split_once(": ").unwrap_or((detail.as_str(), ""));
    let how = if how == "won" { "ended" } else { how };
    let text = format!("{how}, target alive (`{}`): {rest}", foe.reference);
    if foe.may_live {
        (verdict, text)
    } else {
        (Verdict::Fail, format!("{text}; wanted the target dead"))
    }
}

/// A fight step's row: the result wanted (or alive: `won` or `ended`). With
/// `end_combat`, a standstill (`timeout`) passes too: the player ends it.
fn fight_row(
    id: u64,
    expect: Option<&str>,
    end_combat: bool,
    evidence: &Evidence,
) -> (Verdict, String) {
    let Some(f) = evidence.fights.get(&id) else {
        return (
            Verdict::Fail,
            format!("no `fights` row for record {id} (the replay did not reach it)"),
        );
    };
    // A player killed before the step reads `no_combat`: nobody alive.
    let dead = f.player_hp <= 0 && expect != Some("died");
    let standstill = end_combat && f.result == "timeout" && !dead;
    let ok = standstill
        || match expect {
            _ if dead => false,
            Some(FIGHT_ALIVE) => matches!(f.result.as_str(), "won" | "ended" | "no_combat"),
            Some(want) => f.result == want,
            None => matches!(f.result.as_str(), "won" | "ended"),
        };
    let want = expect.map_or("won or ended (alive)".to_owned(), str::to_owned);
    // `won` with nobody killed is no victory: the fight is over because
    // nobody was left to fight (or reach).
    let result = match f.result.as_str() {
        "won" if f.killed.is_empty() => "over, nobody killed (no enemy present or reached)",
        "no_combat" => "no combat began (no enemy present)",
        super::play::fight::THROWN_OUT => "thrown out of the map (neither won nor lost)",
        other => other,
    };
    let detail = format!(
        "{}: {} rounds, {} ticks, player HP {}, {} killed{}",
        result,
        f.rounds,
        f.ticks,
        f.player_hp,
        f.killed.len(),
        if standstill {
            "; the player asks to end combat".to_owned()
        } else if ok {
            String::new()
        } else {
            format!("; wanted {want}")
        }
    );
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
}

fn field<'a>(record: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    record.get("fields")?.get(key)?.as_str()
}

/// Reads the engine's stderr (one JSON record per line; anything else is
/// kept as an error line when it mentions an error).
pub fn read(stderr: &str, exit_code: Option<i32>, timed_out: bool) -> Evidence {
    let mut e = Evidence {
        exit_code,
        timed_out,
        ..Evidence::default()
    };
    let prefix = format!("{PROBE_LAYER}: ");
    let mut current: Option<u32> = None;
    let mut last_command = 0u64;
    // Refused attacks whose action is not known yet.
    let mut refused_now = 0u32;
    let mut hurt_by = None;
    // Simulated health: the last blow that would have killed, and how many
    // of each list still wait for their step's end.
    let mut lethal: Option<Blow> = None;
    let (mut open_hits, mut open_obstacles) = (0, 0);
    for (n, line) in stderr.lines().enumerate() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            if line.to_ascii_lowercase().contains("error") || line.contains("panicked") {
                e.errors.push(line.chars().take(400).collect());
            }
            continue;
        };
        let message = field(&record, "message").unwrap_or("");
        let level = record.get("level").and_then(|v| v.as_str()).unwrap_or("");
        // Before the first map there is no player to be dead.
        if e.died.is_none()
            && !e.maps_loaded.is_empty()
            && let Some(command) = death_of(&record)
        {
            e.died = Some(Death {
                command,
                by: hurt_by.clone(),
            });
        }
        if message == "fight finished"
            && let Some(command) = record["fields"]["command_id"].as_u64()
        {
            for blow in e.hits.iter_mut().skip(open_hits) {
                blow.command = command;
            }
            for blow in e.obstacles.iter_mut().skip(open_obstacles) {
                blow.command = command;
            }
            (open_hits, open_obstacles) = (e.hits.len(), e.obstacles.len());
        }
        if message == "replay finished" {
            e.finished = true;
        }
        if message == "debug command applied" || message == "debug command refused" {
            let refused = message.ends_with("refused");
            let text = format!(
                "{}{}",
                field(&record, "command").unwrap_or(""),
                field(&record, "error")
                    .map(|err| format!(": {err}"))
                    .unwrap_or_default()
            );
            e.debug.push((refused, text));
            continue;
        }
        if (message == "bot outcome" || message == "bot approach ended")
            && let Some(id) = record
                .get("fields")
                .and_then(|f| f.get("command_id"))
                .and_then(|v| v.as_u64())
        {
            let of = if field(&record, "op") == Some("fight") {
                id
            } else {
                last_command
            };
            if refused_now > 0 {
                *e.refused_attacks.entry(of).or_default() += std::mem::take(&mut refused_now);
            }
            last_command = id;
            let outcome = e.outcomes.entry(id).or_default();
            outcome.op = field(&record, "op").unwrap_or("").to_owned();
            if message == "bot outcome" {
                outcome.refused = (field(&record, "outcome") == Some("refused"))
                    .then(|| field(&record, "reason").unwrap_or("no reason").to_owned());
            } else {
                outcome.ended = field(&record, "result").map(str::to_owned);
                outcome.stood = record["fields"]["hex"]
                    .as_i64()
                    .and_then(|h| i32::try_from(h).ok());
                outcome.storey = record["fields"]["elevation"]
                    .as_i64()
                    .and_then(|h| i32::try_from(h).ok());
                outcome.map = field(&record, "map").map(str::to_owned);
            }
            continue;
        }
        if message == "world diagnostic" {
            let error = field(&record, "error").unwrap_or("");
            // A layer's script the engine refused at load (its stack model
            // or word set): the whole program never runs, so it is a
            // refusal as well as a diagnostic.
            if error.contains("refused at load") {
                e.refusals.push((n, error.chars().take(400).collect()));
            }
            if error.starts_with("attack sequence refused") {
                refused_now += 1;
                e.sequence_refusals
                    .entry(last_command)
                    .or_insert_with(|| error.to_owned());
            }
            e.diagnostics.push(error.to_owned());
            continue;
        }
        if message == "interactive map preview loaded" {
            e.maps_loaded
                .push(field(&record, "map").unwrap_or("").to_owned());
            e.map_loads.push((
                field(&record, "map").unwrap_or("").to_owned(),
                current.unwrap_or(0),
            ));
        }
        if let Some(text) = message.strip_prefix(&prefix) {
            if let Some(blow) = text.strip_prefix("hit|") {
                e.hits.extend(Blow::parse(blow));
                continue;
            }
            if let Some(blow) = text.strip_prefix("lethal|") {
                lethal = Blow::parse(blow);
                continue;
            }
            if text.starts_with("down|") {
                e.obstacles.extend(lethal.take());
                continue;
            }
            if let Some(name) = text.strip_prefix("hurt ") {
                hurt_by = Some(name.to_owned());
                continue;
            }
            match parse_line_in(text, current) {
                // Answered already: a press that brings the probe's count
                // back after a load. The first answer is the step's.
                Some(ProbeLine::Begin(press))
                    if e.probes.get(&press).is_some_and(|p| p.complete) =>
                {
                    current = None;
                }
                Some(ProbeLine::Begin(press)) => {
                    current = Some(press);
                    e.probes.insert(
                        press,
                        ProbeRead {
                            line: n,
                            ..ProbeRead::default()
                        },
                    );
                }
                Some(ProbeLine::End(press)) => {
                    if let Some(p) = e.probes.get_mut(&press) {
                        p.complete = true;
                    }
                    current = None;
                }
                Some(other) => {
                    let Some(press) = other.press() else {
                        continue;
                    };
                    if current != Some(press) {
                        continue;
                    }
                    let Some(p) = e.probes.get_mut(&press) else {
                        continue;
                    };
                    match other {
                        ProbeLine::Set {
                            skill,
                            before,
                            after,
                            ..
                        } => p.sets.push((skill, before, after)),
                        ProbeLine::Experience {
                            before,
                            after,
                            level,
                            hit_points,
                            ..
                        } => p.experience.push((before, after, level, hit_points)),
                        ProbeLine::Map {
                            map,
                            elevation,
                            hex,
                            ..
                        } => p.map = Some((map, elevation, hex)),
                        ProbeLine::Global { index, value, .. } => {
                            p.globals.insert(index, value);
                        }
                        ProbeLine::Item { pid, count, .. } => {
                            p.items.insert(pid, count);
                        }
                        ProbeLine::Skill { skill, value, .. } => {
                            p.skills.insert(skill, value);
                        }
                        ProbeLine::Area { area, known, .. } => {
                            p.areas.insert(area, known);
                        }
                        ProbeLine::CurrentArea { area, .. } => p.area = Some(area),
                        ProbeLine::Hour { time, .. } => p.hour = Some(time),
                        ProbeLine::Equip {
                            pid,
                            on,
                            before,
                            after,
                            ..
                        } => p.equips.push((pid, on, before, after)),
                        ProbeLine::Equipped { pid, slot, .. } => {
                            p.equipped.insert(pid, slot);
                        }
                        ProbeLine::Kill { id, found, .. } => p.kills.push((id, found)),
                        ProbeLine::Interface { disabled, mode, .. } => {
                            p.interface = Some((disabled, mode));
                        }
                        ProbeLine::Dialogue { object, .. } => p.dialogue = Some(object),
                        ProbeLine::Hand { pid, charges, .. } => p.hand = Some((pid, charges)),
                        ProbeLine::Injuries { limbs, .. } => p.limbs = Some(limbs),
                        ProbeLine::Object {
                            id,
                            found,
                            pid,
                            flags,
                            elevation,
                            hex,
                            ..
                        } => {
                            p.objects.insert(
                                id,
                                ObjectRead {
                                    found,
                                    pid,
                                    flags,
                                    elevation,
                                    hex,
                                },
                            );
                        }
                        _ => {}
                    }
                }
                None => {}
            }
            continue;
        }
        if record.get("target").and_then(|v| v.as_str()) == Some("vault_debug")
            && message.contains(": ")
            && !message.starts_with("tick ")
        {
            e.mod_log.push(message.chars().take(300).collect());
        }
        if message.to_ascii_lowercase().contains("refused") {
            e.refusals.push((
                n,
                format!(
                    "{message} {}",
                    record
                        .get("fields")
                        .map(|f| f.to_string())
                        .unwrap_or_default()
                )
                .chars()
                .take(400)
                .collect(),
            ));
        } else if level == "ERROR" {
            e.errors.push(
                format!(
                    "{message} {}",
                    record
                        .get("fields")
                        .map(|f| f.to_string())
                        .unwrap_or_default()
                )
                .chars()
                .take(400)
                .collect(),
            );
        }
    }
    if refused_now > 0 {
        *e.refused_attacks.entry(last_command).or_default() += refused_now;
    }
    e
}

/// A step's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    /// An action that was sent and that nothing reported refused.
    Done,
    Pass,
    Fail,
    /// An assertion the engine gives no way to check headless.
    Unsupported,
    /// A step after the player's death: the run stopped there.
    NotReached,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Self::Done => "DONE",
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Unsupported => "UNSUPPORTED",
            Self::NotReached => "NOT REACHED",
        }
    }
    pub fn failed(self) -> bool {
        matches!(self, Self::Fail | Self::Unsupported | Self::NotReached)
    }
}

/// One row of the checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub step: String,
    pub kind: String,
    pub verdict: Verdict,
    pub detail: String,
    /// Debug teleports of the step that count as shortcuts.
    #[serde(skip_serializing_if = "is_zero")]
    pub teleports: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The table rows of a run: one per step, then the run's own (the engine's
/// exit and finish).
pub fn evaluate(plan: &RunPlan, index: &super::index::StoryIndex, evidence: &Evidence) -> Vec<Row> {
    let mut rows = Vec::new();
    for (at, step) in plan.steps.iter().enumerate() {
        let refused: Vec<String> = step
            .debug
            .iter()
            .filter_map(|k| match evidence.debug.get(*k) {
                Some((true, text)) => Some(format!("debug command refused: {text}")),
                None => Some(format!("debug command {k} has no outcome in the log")),
                Some((false, _)) => None,
            })
            .collect();
        let (verdict, detail) = match &step.check {
            Some(_) if !refused.is_empty() => (
                Verdict::Fail,
                format!("{}; {}", step.sent, refused.join("; ")),
            ),
            None => {
                if !refused.is_empty() {
                    (
                        Verdict::Fail,
                        format!("{}; {}", step.sent, refused.join("; ")),
                    )
                } else if let (true, Some((id, expect, _))) = (step.sliced, &step.fight) {
                    let (verdict, detail) =
                        fight_step_row(step, *id, expect.as_deref(), false, index, evidence);
                    match evidence.played.get(&step.number) {
                        Some(p) if p.ok => (verdict, format!("{detail}; {}", p.detail)),
                        Some(p) => (Verdict::Fail, format!("{detail}; {}", p.detail)),
                        None => (Verdict::Fail, format!("{detail}; not played")),
                    }
                } else if step.live {
                    match evidence.played.get(&step.number) {
                        Some(p) if p.ok => (Verdict::Pass, format!("{}: {}", step.sent, p.detail)),
                        Some(p) => (Verdict::Fail, format!("{}: {}", step.sent, p.detail)),
                        None => (Verdict::Fail, format!("{}: not played", step.sent)),
                    }
                } else if let Some((id, expect, end_combat)) = &step.fight {
                    fight_step_row(step, *id, expect.as_deref(), *end_combat, index, evidence)
                } else if let Some(row) = step_row(step, index, evidence) {
                    row
                } else if let Some((pid, on)) = step.equip {
                    equip_row(pid, on, step, evidence)
                } else if let Some(amount) = step.experience {
                    match step
                        .probe
                        .and_then(|p| evidence.probes.get(&p))
                        .and_then(|p| p.experience.first())
                    {
                        Some(&(before, after, level, hit_points)) => (
                            if after > before {
                                Verdict::Pass
                            } else {
                                Verdict::Fail
                            },
                            format!(
                                "experience {before} -> {after} ({amount} given), level {level}, \
                                 {hit_points} hit points at most"
                            ),
                        ),
                        None => (Verdict::Fail, format!("{}: no answer", step.sent)),
                    }
                } else if let Some((skill, value)) = step.set {
                    match step
                        .probe
                        .and_then(|p| evidence.probes.get(&p))
                        .and_then(|p| p.sets.iter().find(|s| s.0 == skill))
                    {
                        Some(&(_, before, after)) if after >= value => {
                            (Verdict::Pass, format!("skill {skill}: {before} -> {after}"))
                        }
                        Some(&(_, before, after)) => (
                            Verdict::Fail,
                            format!("skill {skill}: {before} -> {after}, wanted at least {value}"),
                        ),
                        None => (
                            Verdict::Fail,
                            format!(
                                "skill {skill}: no probe output for probe {} (the key never \
                                 reached the probe)",
                                step.probe.unwrap_or(0)
                            ),
                        ),
                    }
                } else {
                    (Verdict::Done, step.sent.clone())
                }
            }
            Some(check) => check_row(check, step.probe, index, evidence),
        };
        // A played walk onto an exit grid is judged by where it ended.
        let (verdict, detail) = match walk_row(step, index, evidence) {
            Some((Verdict::Fail, text)) => (Verdict::Fail, text),
            Some((v, text)) if step.check.is_none() => (v, text),
            _ => (verdict, detail),
        };
        // A DONE says only that the records were sent: the engine's own
        // answer to them is asked too.
        let (verdict, detail) = match (verdict, engine_answer(plan, at, evidence)) {
            (Verdict::Done, Some((Verdict::Done, note))) => {
                (Verdict::Done, format!("{detail}; {note}"))
            }
            (Verdict::Done, Some((v, why))) => (v, format!("{detail}; {why}")),
            _ => (verdict, detail),
        };
        let (verdict, detail) = match reader_row(plan, at, evidence) {
            Some((v, why)) if !verdict.failed() => (v, format!("{detail}; {why}")),
            _ => (verdict, detail),
        };
        // Under a reader the engine takes a step's records and does
        // nothing with them.
        let (verdict, detail) = if reader_is_open(step.reader_before, evidence) {
            (
                Verdict::Fail,
                format!(
                    "a reader is open (the engine does not give its title): it was open \
                     when this step was sent; a recording taken opens by itself; {detail}"
                ),
            )
        } else {
            (verdict, detail)
        };
        let detail = if step.teleports.is_empty() {
            detail
        } else {
            format!(
                "{detail}; counted as shortcuts: {}",
                step.teleports
                    .iter()
                    .map(
                        |d| d.map_or("a teleport of a length not known".to_owned(), |d| {
                            format!("a teleport of {d} hexes")
                        })
                    )
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        rows.push(Row {
            step: step.label.clone(),
            kind: step.kind.to_owned(),
            verdict,
            detail,
            teleports: step.teleports.len(),
        });
    }
    let engine_ok = evidence.exit_code == Some(0) && evidence.finished && !evidence.timed_out;
    rows.push(Row {
        teleports: 0,
        step: "--".to_owned(),
        kind: "engine".to_owned(),
        verdict: if engine_ok {
            Verdict::Pass
        } else {
            Verdict::Fail
        },
        detail: format!(
            "exit {}, replay {}{}; {} script refusals, {} world diagnostics, {} engine errors, \
             maps loaded: {}",
            evidence
                .exit_code
                .map_or("none".to_owned(), |c| c.to_string()),
            if evidence.finished {
                "finished"
            } else {
                "NOT finished"
            },
            if evidence.timed_out {
                ", stopped (timeout)"
            } else {
                ""
            },
            evidence.refusals.len(),
            evidence.diagnostics.len(),
            evidence.errors.len(),
            if evidence.maps_loaded.is_empty() {
                "none".to_owned()
            } else {
                evidence.maps_loaded.join(" ")
            }
        ),
    });
    let death = death_step(plan, evidence);
    note_unrequested_maps(plan, index, evidence, &mut rows);
    if let Some((at, number)) = death {
        let said = evidence
            .died
            .as_ref()
            .map_or_else(|| DIED.to_owned(), Death::said);
        if let Some(row) = rows.get_mut(at) {
            row.verdict = Verdict::Fail;
            row.detail = format!("{said}; {}", row.detail);
        }
        for row in rows.iter_mut().take(plan.steps.len()).skip(at + 1) {
            row.verdict = Verdict::NotReached;
            row.detail = format!("not reached; the player is dead since step {number}");
        }
    }
    if let Some(row) = unanswered_probes(plan, evidence, death.map(|d| d.1)) {
        rows.push(row);
    }
    rows
}

/// The step whose closing question (its record in `alive`) is the first at or
/// after `command`; the last step when the death showed only after all of them.
fn dying_step(alive: impl ExactSizeIterator<Item = Option<u64>>, command: u64) -> Option<usize> {
    let last = alive.len().checked_sub(1);
    let mut alive = alive;
    alive.position(|a| a.is_some_and(|a| a >= command)).or(last)
}

/// The step in which the player died, by its index in the plan and its
/// number: the first whose closing question was asked at or after the line
/// that showed the death; without such a line, a fight whose summary row
/// shows the hit points gone. A fight that wants the death is no fault.
fn death_step(plan: &RunPlan, evidence: &Evidence) -> Option<(usize, usize)> {
    if let Some(death) = &evidence.died {
        let at = dying_step(plan.steps.iter().map(|s| s.alive), death.command)?;
        let step = &plan.steps[at];
        let wanted = step
            .fight
            .as_ref()
            .is_some_and(|f| f.1.as_deref() == Some("died"));
        return (!wanted).then_some((at, step.number));
    }
    plan.steps.iter().enumerate().find_map(|(i, s)| {
        let (id, expect, _) = s.fight.as_ref()?;
        let f = evidence.fights.get(id)?;
        (f.player_hp <= 0 && expect.as_deref() != Some("died")).then_some((i, s.number))
    })
}

/// A map the engine loaded that the scenario did not ask for (a stand on
/// it, a way out through one of its exits, an entrance), named in the row
/// of the step after which it appeared. The log gives no tick for a load:
/// it is matched by the probe press standing last before it, and the first
/// step whose own probe came after that press is the one it belongs to.
fn note_unrequested_maps(
    plan: &RunPlan,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
    rows: &mut [Row],
) {
    let stem_of = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or(path);
        name.strip_suffix(".map")
            .unwrap_or(name)
            .to_ascii_lowercase()
    };
    let asked = |stem: &str| {
        plan.maps_asked.iter().any(|m| m == stem)
            || plan.maps_asked.iter().any(|m| {
                index.exits.iter().any(|x| {
                    x.map.eq_ignore_ascii_case(m)
                        && x.to_stem
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(stem))
                })
            })
    };
    for (path, press) in &evidence.map_loads {
        let stem = stem_of(path);
        if asked(&stem) {
            continue;
        }
        let after = |s: &super::plan::StepPlan| s.probe.or(s.walk.as_ref().map(|w| w.after));
        let at = plan
            .steps
            .iter()
            .position(|s| match after(s) {
                Some(n) => n > *press,
                None => s.before.is_some_and(|b| b >= *press),
            })
            .or(plan.steps.len().checked_sub(1));
        if let Some(row) = at.and_then(|i| rows.get_mut(i)) {
            row.detail.push_str(&format!(
                "; a map the scenario did not ask for was loaded after probe {press}: `{stem}` \
                 (an encounter or a stray click; the engine's log has no tick for a load, so it \
                 is matched by the probes around it)"
            ));
        }
    }
}

/// A probe the engine did not answer leaves every check and judgement
/// that reads it unsaid, and a step with no read to judge stays done: the
/// run ends failed, with how many were not answered and the first. Only a
/// run with unanswered probes gets the row.
fn unanswered_probes(plan: &RunPlan, evidence: &Evidence, death: Option<usize>) -> Option<Row> {
    let asked = plan.probes;
    let missing: Vec<u32> = (1..=asked)
        .filter(|n| !evidence.probes.get(n).is_some_and(|p| p.complete))
        .collect();
    let first = *missing.first()?;
    let at = plan
        .steps
        .iter()
        .find(|s| {
            s.probe == Some(first)
                || s.before == Some(first)
                || s.walk
                    .as_ref()
                    .is_some_and(|w| w.before == first || w.after == first)
        })
        .map_or(String::new(), |s| format!(" (step {})", s.label.trim()));
    let why = evidence
        .diagnostics
        .iter()
        .find(|d| d.contains("unloaded"))
        .map(|d| format!("the engine said: {d}"))
        .or_else(|| {
            death.map(|n| {
                format!("the player is dead since step {n}, and no probe was answered after it")
            })
        })
        .unwrap_or_else(|| {
            "the engine did not run the probe (the replay ended early, or a screen took the key)"
                .to_owned()
        });
    Some(Row {
        teleports: 0,
        step: "--".to_owned(),
        kind: "probes".to_owned(),
        verdict: Verdict::Fail,
        detail: format!(
            "{} of {asked} probes were not answered, the first is probe {first}{at}; {why}",
            missing.len()
        ),
    })
}

/// Where an item is, in words.
fn slot_words(slot: i32) -> String {
    match slot {
        0 => "worn (slot 0)".to_owned(),
        1 | 2 => format!("held (slot {slot})"),
        NO_SLOT => "neither worn nor held".to_owned(),
        other => format!("in slot {other}"),
    }
}

/// An item put on or taken off: its slot after the press says.
fn equip_row(
    pid: u32,
    on: bool,
    step: &super::plan::StepPlan,
    evidence: &Evidence,
) -> (Verdict, String) {
    let press = step.probe.unwrap_or(0);
    let read = evidence.probes.get(&press);
    let Some(&(_, _, before, after)) =
        read.and_then(|p| p.equips.iter().find(|e| e.0 == pid && e.1 == on))
    else {
        return (
            Verdict::Fail,
            format!(
                "{}; no probe output for probe {press} (the key never reached the probe)",
                step.sent
            ),
        );
    };
    let carried = read.and_then(|p| p.items.get(&pid).copied()).unwrap_or(0);
    let ok = if on {
        after != NO_SLOT
    } else {
        after == NO_SLOT
    };
    let mut detail = format!(
        "{}: {} -> {}, carries {carried}",
        step.sent,
        slot_words(before),
        slot_words(after)
    );
    if !ok {
        detail.push_str(if on && carried == 0 {
            "; the player carries none (give_item first)"
        } else if on {
            "; the engine did not put it on"
        } else {
            "; the engine did not take it off"
        });
    }
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
}

/// Whether the time `hhmm` lies in the hours `from..to`; a range with
/// `from` above `to` goes over midnight.
fn hour_row(hhmm: i32, from: u8, to: u8) -> (Verdict, String) {
    let hour = hhmm / 100;
    let (a, b) = (i32::from(from), i32::from(to));
    let inside = if a < b {
        hour >= a && hour < b
    } else {
        hour >= a || hour < b
    };
    let verdict = if inside { Verdict::Pass } else { Verdict::Fail };
    (
        verdict,
        format!(
            "it is {hour:02}:{:02}, wanted from {from} to before {to}",
            hhmm % 100
        ),
    )
}

fn check_row(
    check: &Check,
    probe: Option<u32>,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> (Verdict, String) {
    let press = probe.unwrap_or(0);
    let read = evidence.probes.get(&press).filter(|p| p.complete);
    let missing = || {
        (
            Verdict::Fail,
            format!(
                "no probe output for probe {press}: the engine did not run the probe there (the \
                 replay ended early, or a screen took the key)"
            ),
        )
    };
    match check {
        Check::Unresolved(why) => (Verdict::Fail, why.clone()),
        Check::Hour { from, to } => {
            let Some(time) = read.and_then(|p| p.hour) else {
                return missing();
            };
            hour_row(time, *from, *to)
        }
        Check::Injured { limbs } => {
            let Some(is) = read.and_then(|p| p.limbs) else {
                return missing();
            };
            let text = format!("crippled: {}", emit::probe::limbs(is));
            if is == *limbs {
                (Verdict::Pass, text)
            } else {
                let want = emit::probe::limbs(*limbs);
                (Verdict::Fail, format!("{text}; wanted {want}"))
            }
        }
        Check::Message { text } => (
            Verdict::Unsupported,
            format!(
                "\"{text}\": the engine writes no message-window line to any headless output \
                 (no log line, no state dump), so a message cannot be read back"
            ),
        ),
        Check::ZeroRefusals => {
            let limit = read.map_or(usize::MAX, |p| p.line);
            let found: Vec<&String> = evidence
                .refusals
                .iter()
                .filter(|(line, _)| *line < limit)
                .map(|(_, text)| text)
                .collect();
            if found.is_empty() {
                (Verdict::Pass, "0 refusals so far".to_owned())
            } else {
                (
                    Verdict::Fail,
                    format!("{} refusals so far, first: {}", found.len(), found[0]),
                )
            }
        }
        Check::QuestStage {
            quest,
            stage_global,
            stage,
            compare,
            done,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.globals.get(stage_global) else {
                return missing();
            };
            let mut ok = compare.holds(i64::from(got), i64::from(*stage));
            let mut detail = format!(
                "{quest} stage {got} (GVAR {stage_global}), wanted {} {stage}",
                compare.symbol()
            );
            if let Some((g, bit, want)) = done {
                let word = read.globals.get(g).copied().unwrap_or(0);
                let set = word & (1 << bit) != 0;
                ok &= set == *want;
                detail.push_str(&format!(
                    "; stage {stage} done bit {} (GVAR {g} = {word}, bit {bit}), wanted {}",
                    if set { "set" } else { "clear" },
                    if *want { "set" } else { "clear" }
                ));
            }
            (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
        }
        Check::Gvar {
            name,
            index: g,
            value,
            compare,
            mask,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.globals.get(g) else {
                return missing();
            };
            let (have, want) = match mask {
                Some(m) => (got & m, value & m),
                None => (got, *value),
            };
            let ok = compare.holds(i64::from(have), i64::from(want));
            (
                if ok { Verdict::Pass } else { Verdict::Fail },
                format!(
                    "{name} (GVAR {g}) = {got}{}, wanted {} {want}",
                    mask.map_or(String::new(), |m| format!(" (mask {m:#x}: {have})")),
                    compare.symbol()
                ),
            )
        }
        Check::Map { stem, number } => {
            let Some(read) = read else { return missing() };
            let Some((map, elevation, hex)) = read.map else {
                return missing();
            };
            let name = index
                .map_stem(map)
                .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
            (
                if i64::from(map) == i64::from(*number) {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "on {name} elevation {elevation} hex {hex}, wanted `{stem}` (map {number})"
                ),
            )
        }
        Check::AreaKnown { area, name, known } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.areas.get(area) else {
                return missing();
            };
            let is = got != 0;
            (
                if is == *known {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "area {area} \"{name}\" is {} on the world map (metarule 17 = {got}), wanted \
                     {}",
                    if is { "known" } else { "not known" },
                    if *known { "known" } else { "not known" }
                ),
            )
        }
        Check::Travel {
            area,
            name,
            entrance,
            before,
            after,
            orders,
        } => travel_row(
            *area,
            name,
            entrance.as_ref(),
            (*before, *after),
            *orders,
            index,
            evidence,
        ),
        Check::Visible {
            target,
            candidates,
            hidden,
            near,
        } => {
            let Some(read) = read else { return missing() };
            let Some((map, elevation, hex)) = read.map else {
                return missing();
            };
            let wanted = (*hidden, *near);
            visible_row(
                target,
                candidates,
                wanted,
                (map, elevation, hex),
                read,
                index,
            )
        }
        Check::Killed { target, candidates } => {
            let Some(read) = read else { return missing() };
            let killed: Vec<String> = candidates
                .iter()
                .filter(|c| {
                    c.id.as_ref()
                        .is_ok_and(|id| read.kills.iter().any(|k| k.0 == *id && k.1))
                })
                .map(|c| format!("`{}` (object {})", c.reference, c.id.clone().unwrap_or(0)))
                .collect();
            if killed.is_empty() {
                (
                    Verdict::Fail,
                    format!(
                        "no placed entry of `{target}` was found on the player's map to kill \
                         (kill lines: {:?})",
                        read.kills
                    ),
                )
            } else {
                (
                    Verdict::Pass,
                    format!(
                        "PRECONDITION: killed {} with kill_critter: his death script is not run, \
                         so quests do not see it (checked in play on one person: his \
                         MF_ACTOR_<REF>_DEAD stayed 0 and the quest variable waiting for his \
                         death too, after 3000 ticks)",
                        killed.join(", ")
                    ),
                )
            }
        }
        Check::Equipped {
            item,
            pid,
            equipped,
        } => {
            let Some(read) = read else { return missing() };
            let Some(&slot) = read.equipped.get(pid) else {
                return missing();
            };
            let carried = read.items.get(pid).copied().unwrap_or(0);
            let is = slot != NO_SLOT;
            (
                if is == *equipped {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!(
                    "`{item}` (PID {pid}) {}, carries {carried}; wanted {}",
                    slot_words(slot),
                    if *equipped {
                        "worn or held"
                    } else {
                        "neither worn nor held"
                    }
                ),
            )
        }
        Check::Inventory { item, pid, count } => {
            let Some(read) = read else { return missing() };
            let Some(&got) = read.items.get(pid) else {
                return missing();
            };
            (
                if i64::from(got) >= i64::from(*count) {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                format!("carries {got} of `{item}` (PID {pid}), wanted at least {count}"),
            )
        }
    }
}

/// `assert_visible`: the target's entries on the player's map (by the
/// probe's map number), each looked up by its id. Visible: found with its
/// PID, on the player's elevation, the hidden flag clear. `wanted`: nobody
/// seen though an entry is there, or somebody seen near a hex.
fn visible_row(
    target: &str,
    candidates: &[super::plan::Candidate],
    (want_hidden, near): (bool, Option<(i32, i32)>),
    (map, elevation, hex): (i32, i32, i32),
    read: &ProbeRead,
    index: &super::index::StoryIndex,
) -> (Verdict, String) {
    let map_name = index
        .map_stem(map)
        .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
    let here: Vec<&super::plan::Candidate> = candidates
        .iter()
        .filter(|c| i64::from(c.map_number) == i64::from(map))
        .collect();
    if here.is_empty() {
        let elsewhere: BTreeMap<&str, usize> =
            candidates.iter().fold(BTreeMap::new(), |mut m, c| {
                *m.entry(c.map.as_str()).or_default() += 1;
                m
            });
        return (
            Verdict::Fail,
            format!(
                "`{target}` has no placed entry on the player's map {map_name}: its entries are on {}",
                elsewhere
                    .iter()
                    .map(|(m, n)| format!("`{m}` ({n})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let (mut there, mut visible, mut close) = (false, false, false);
    let mut words = Vec::new();
    for c in &here {
        let what = if c.presence {
            format!("presence copy `{}`", c.reference)
        } else {
            format!("`{}`", c.reference)
        };
        let id = match &c.id {
            Ok(id) => *id,
            Err(why) => {
                words.push(format!("{what}: {why}"));
                continue;
            }
        };
        let Some(o) = read.objects.get(&id) else {
            words.push(format!("{what} (object {id}): no probe output"));
            continue;
        };
        if !o.found {
            words.push(format!(
                "{what} (object {id}): no placed object of the world holds the id (removed, \
                 picked up or renumbered)"
            ));
            continue;
        }
        if c.pid.is_some_and(|p| i64::from(p) != i64::from(o.pid)) {
            words.push(format!(
                "{what} (object {id}): the object holding the id has PID {:#x}, not {:#x}: \
                 another object",
                o.pid,
                c.pid.unwrap_or(0)
            ));
            continue;
        }
        let hidden = o.flags & FLAG_HIDDEN != 0;
        let level = o.elevation == elevation;
        there = true;
        let state = match (hidden, level) {
            (false, true) => {
                visible = true;
                close |= near.is_none_or(|(hex, within)| {
                    vault_formats::HexGrid::lattice_distance(o.hex, hex).is_ok_and(|d| d <= within)
                });
                "shown"
            }
            (true, _) => "HIDDEN (its hidden flag is set: neither drawn nor clickable)",
            (false, false) => "shown, but on another elevation than the player",
        };
        words.push(format!(
            "{what} (object {id}) at hex {} elevation {}: {state}",
            o.hex, o.elevation
        ));
    }
    if want_hidden {
        words.push("wanted hidden".to_owned());
    }
    if let Some((hex, within)) = near {
        words.push(format!("wanted at most {within} steps from hex {hex}"));
    }
    let good = if want_hidden {
        there && !visible
    } else {
        close
    };
    (
        if good { Verdict::Pass } else { Verdict::Fail },
        format!(
            "player on {map_name} elevation {elevation} hex {hex}; {}",
            words.join("; ")
        ),
    )
}

/// `travel_area`: the area known before (the world map refuses an unknown
/// one), then the player on a map of the area (its entrance's map when the
/// build has it).
fn travel_row(
    area: u32,
    name: &str,
    entrance: Option<&super::plan::TravelEntrance>,
    (before, after): (u32, u32),
    orders: (u64, u64),
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> (Verdict, String) {
    let complete = |press: u32| evidence.probes.get(&press).filter(|p| p.complete);
    let (Some(first), Some(last)) = (complete(before), complete(after)) else {
        return (
            Verdict::Fail,
            format!(
                "no probe output for probes {before} and {after}: the engine did not run the \
                 probe there (the replay ended early)"
            ),
        );
    };
    let known = first.areas.get(&area).copied().unwrap_or(0) != 0;
    if !known {
        return (
            Verdict::Fail,
            format!(
                "area {area} \"{name}\" is not known on the world map before the travel (what \
                 mark_area_known sets): the world map shows no button for it and refuses the \
                 travel"
            ),
        );
    }
    let (Some((map, elevation, hex)), Some(now)) = (last.map, last.area) else {
        return (
            Verdict::Fail,
            format!("probe {after} has no map or area line"),
        );
    };
    let map_name = index
        .map_stem(map)
        .map_or_else(|| format!("map {map}"), |s| format!("`{s}` (map {map})"));
    let mut ok = i64::from(now) == i64::from(area);
    let mut detail = format!(
        "area {area} \"{name}\" known; after the travel on {map_name} elevation {elevation} hex \
         {hex}, whose area is {now}"
    );
    if let Some(super::plan::TravelEntrance {
        slot,
        label,
        map: Some((stem, number)),
    }) = entrance
    {
        let there = i64::from(map) == i64::from(*number);
        // A satellite area's one entrance is a map of the area it shares a
        // window with (contracts 14.4), whose area the map reports: being
        // on the entrance's map is being in the area.
        let shared = there && i64::from(now) != i64::from(area);
        ok = there && (ok || shared);
        let note = if !there {
            ": not there".to_owned()
        } else if shared {
            format!(", a map of area {now} (an entrance it shares): there")
        } else {
            String::new()
        };
        detail.push_str(&format!(
            "; entrance {slot} \"{label}\" leads to `{stem}` (map {number}){note}"
        ));
    }
    if !ok && map < 0 {
        detail.push_str("; ");
        detail.push_str(&never_entered(orders, evidence));
    } else if !ok && i64::from(now) != i64::from(area) {
        detail.push_str(
            "; not in the area (the journey did not end there in the wait, an encounter took \
             the party, or the world map was not reached)",
        );
    }
    (if ok { Verdict::Pass } else { Verdict::Fail }, detail)
}

/// Why a travel that left the player on no map did not get in, from what the
/// engine said of its world map orders (`command_id`s `first` to `last`).
/// Either way the area's map was not asked for: this is no map that fails to
/// load.
fn never_entered((first, last): (u64, u64), evidence: &Evidence) -> String {
    let said: Vec<&Outcome> = evidence
        .outcomes
        .range(first..=last)
        .map(|(_, o)| o)
        .filter(|o| o.op == "travel_to")
        .collect();
    let taken = said.iter().filter(|o| o.refused.is_none()).count();
    match said.iter().find_map(|o| o.refused.as_deref()) {
        Some(why) if taken == 0 => format!(
            "all {} orders were refused ({why}): the travel never started, look at the steps \
             before it; the area's map was never asked for",
            said.len()
        ),
        _ => format!(
            "on no map after {taken} orders the engine took: the journeys ended beside the \
             area's circle (the engine heads for a point up to {} pixels a side off its centre \
             and enters only from inside), or the last was still under way; the area's map was \
             never asked for",
            emit::city::TRAVEL_JITTER
        ),
    }
}

/// The checklist as a fixed-width table.
/// One obstacle of a run with simulated health, by the step it fell in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Obstacle {
    pub step: String,
    /// Which one of this step's (from 1).
    pub number: usize,
    /// The rounds the step's fight had when it ended.
    pub rounds: Option<u64>,
    #[serde(flatten)]
    pub blow: Blow,
    /// Every blow on the player in the step: who, with what, how often and
    /// the damage in all.
    pub blows: Vec<(String, String, usize, i64)>,
}

/// The obstacles of a run, fight after fight.
pub fn obstacles(
    plan: &RunPlan,
    index: &super::index::StoryIndex,
    evidence: &Evidence,
) -> Vec<Obstacle> {
    let step_of = |command: u64| {
        // A blow after the last end of a step is the last step's.
        let command = if command == 0 { u64::MAX } else { command };
        dying_step(plan.steps.iter().map(|s| s.alive), command)
    };
    let mut out: Vec<(usize, Obstacle)> = Vec::new();
    for blow in &evidence.obstacles {
        let Some(at) = step_of(blow.command) else {
            continue;
        };
        let mut blows: BTreeMap<(String, String), (usize, i64)> = BTreeMap::new();
        for hit in evidence
            .hits
            .iter()
            .filter(|h| step_of(h.command) == Some(at))
        {
            let sum = blows
                .entry((hit.by.clone(), hit.weapon.clone()))
                .or_default();
            sum.0 += 1;
            sum.1 += hit.damage;
        }
        let step = &plan.steps[at];
        out.push((
            at,
            Obstacle {
                step: step.label.clone(),
                number: 1 + out.iter().filter(|o| o.0 == at).count(),
                rounds: evidence.fights.get(&blow.command).map(|f| f.rounds),
                blow: Blow {
                    map: blow
                        .map
                        .parse()
                        .ok()
                        .and_then(|n| index.map_stem(n))
                        .map_or_else(|| format!("map {}", blow.map), str::to_owned),
                    ..blow.clone()
                },
                blows: blows
                    .into_iter()
                    .map(|((by, weapon), (n, damage))| (by, weapon, n, damage))
                    .collect(),
            },
        ));
    }
    out.sort_by_key(|o| o.0);
    out.into_iter().map(|o| o.1).collect()
}

/// The head and the list a run with simulated health adds to its table.
pub fn obstacle_table(list: &[Obstacle], died: bool) -> String {
    let mut out = format!(
        "\nobstacles (simulated health; not a played run): {}\n",
        list.len()
    );
    for o in list {
        let b = &o.blow;
        out.push_str(&format!(
            "- step {}, #{}: {} hex {}, turn {}: {} with {} for {} (hit points {} of {})\n",
            o.step.trim(),
            o.number,
            b.map,
            b.hex,
            b.turn,
            b.by,
            b.weapon,
            b.damage,
            b.hp,
            b.max
        ));
        for (by, weapon, n, damage) in &o.blows {
            out.push_str(&format!(
                "    in the step: {by} with {weapon}: {n} hits, {damage} damage\n"
            ));
        }
    }
    if died {
        out.push_str(
            "- the player DIED all the same: by something no hook sees (contracts 13.9)\n",
        );
    }
    out
}

pub fn table(name: &str, rows: &[Row]) -> String {
    let w_step = rows
        .iter()
        .map(|r| r.step.len())
        .max()
        .unwrap_or(4)
        .clamp(4, 40);
    let w_kind = rows.iter().map(|r| r.kind.len()).max().unwrap_or(4).max(4);
    let mut out = format!("scenario {name}\n");
    out.push_str(&format!(
        "{:<w_step$}  {:<w_kind$}  {:<11}  {}\n",
        "step", "kind", "result", "detail"
    ));
    for r in rows {
        let step: String = r.step.chars().take(w_step).collect();
        out.push_str(&format!(
            "{step:<w_step$}  {:<w_kind$}  {:<11}  {}\n",
            r.kind,
            r.verdict.word(),
            r.detail
        ));
    }
    let failed = rows.iter().filter(|r| r.verdict.failed()).count();
    let checks = rows.iter().filter(|r| r.verdict != Verdict::Done).count();
    out.push_str(&format!(
        "{}: {} of {checks} checks failed\n",
        if failed == 0 { "PASS" } else { "FAIL" },
        failed
    ));
    out.push_str(&shortcut_line(rows));
    out
}

/// `shortcuts: <n> of <m> steps (<kind> <count>, ...)`, or `shortcuts:
/// none (a played run)`: how much of the run stood in for play.
fn shortcut_line(rows: &[Row]) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let mut actions = 0;
    let mut teleports = 0;
    for r in rows {
        // Step rows only (the run's own rows have no `do` word).
        if r.kind.starts_with("assert_") || !super::scenario::KINDS.contains(&r.kind.as_str()) {
            continue;
        }
        actions += 1;
        teleports += r.teleports;
        if super::scenario::is_shortcut(&r.kind) {
            *counts.entry(r.kind.as_str()).or_default() += 1;
        }
    }
    let total: usize = counts.values().sum::<usize>() + teleports;
    if total == 0 {
        return "shortcuts: none (a played run)\n".to_owned();
    }
    if teleports > 0 {
        counts.insert("exit teleport", teleports);
    }
    let mut by_count: Vec<_> = counts.into_iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let parts: Vec<String> = by_count.iter().map(|(k, n)| format!("{k} {n}")).collect();
    format!(
        "shortcuts: {total} of {actions} steps ({})\n",
        parts.join(", ")
    )
}

// ---- The stage log (`stages.json`, parity plan P0.2) ----------------------

/// The file `test-story` writes beside `evidence.json`: the quest stages,
/// objectives and ending slides each probe saw.
pub const STAGES_FILE: &str = "stages.json";
/// `stages.json`'s schema.
pub const STAGES_SCHEMA: u32 = 1;

/// The values of an objective global (`transpile::ir::objective_state`):
/// shown in the Pip-Boy, and shown struck through.
const OBJECTIVE_SHOWN: i32 = 1;
const OBJECTIVE_COMPLETED: i32 = 2;
/// The bits of a quest's flags global (`transpile::ir::quest_flags`).
const QUEST_RUNNING: i32 = 0x01;
const QUEST_COMPLETED: i32 = 0x02;
const QUEST_FAILED: i32 = 0x04;

/// A quest's state globals, as the build names them (`MF_QUEST_<Q>_*`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchQuest {
    /// `<Q>`: the quest's editor id as a global name (upper case).
    pub quest: String,
    /// `MF_QUEST_<Q>_STAGE`: the highest stage set.
    pub stage: u32,
    /// `MF_QUEST_<Q>_FLAGS`: running, completed, failed.
    pub flags: Option<u32>,
    /// `MF_QUEST_<Q>_DONE<i>`, by `i` (31 stages each).
    pub done: Vec<u32>,
    /// The quest's stage numbers, ascending: bit `k` of the done words is
    /// the `k`-th of them (empty without the build's MIR).
    pub stages: Vec<i32>,
}

/// One objective's global (`MF_QUEST_<Q>_OBJ<n>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchObjective {
    pub quest: String,
    pub objective: i32,
    pub global: u32,
}

/// One row of the layer's `data/endgame.txt` (contracts 11.18): the slide
/// shows when the global holds the value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEnding {
    /// The row's number in the file, from 1 (the show order).
    pub row: usize,
    pub global: u32,
    pub value: i32,
    pub art: String,
    pub narration: String,
}

/// The globals a stage log reads at every probe, from the build's own
/// names: every quest's stage, flags and done words, every objective, and
/// every ending slide's global. No quest is named in code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageWatch {
    pub quests: Vec<WatchQuest>,
    pub objectives: Vec<WatchObjective>,
    pub endings: Vec<WatchEnding>,
}

/// The rows of an `endgame.txt` (`<global>, <value>, <art>, <narration>`;
/// `#` starts a comment). Rows that do not parse are skipped.
pub fn parse_endgame(text: &str) -> Vec<WatchEnding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let (Some(global), Some(value)) = (
            fields.first().and_then(|f| f.parse::<u32>().ok()),
            fields.get(1).and_then(|f| f.parse::<i32>().ok()),
        ) else {
            continue;
        };
        out.push(WatchEnding {
            row: out.len() + 1,
            global,
            value,
            art: fields.get(2).copied().unwrap_or("").to_owned(),
            narration: fields.get(3).copied().unwrap_or("").to_owned(),
        });
    }
    out
}

impl StageWatch {
    /// The watch of a build's quests and globals (`story-index.json`'s
    /// `quests` and `globals`) and its `endgame.txt` rows.
    pub fn new(
        quests: &BTreeMap<String, super::index::IndexQuest>,
        globals: &BTreeMap<String, super::index::IndexGlobal>,
        endings: Vec<WatchEnding>,
    ) -> Self {
        let mut watch = StageWatch {
            endings,
            ..StageWatch::default()
        };
        for (quest, q) in quests {
            let Some(stage) = q.stage else { continue };
            watch.quests.push(WatchQuest {
                quest: quest.clone(),
                stage,
                flags: q.flags,
                done: q.done.clone(),
                stages: q.stages.clone(),
            });
        }
        for (name, g) in globals {
            let Some(rest) = name.strip_prefix("MF_QUEST_") else {
                continue;
            };
            let Some((quest, field)) = rest.rsplit_once('_') else {
                continue;
            };
            let Some(objective) = field
                .strip_prefix("OBJ")
                .and_then(|n| n.parse::<i32>().ok())
            else {
                continue;
            };
            if !quests.contains_key(quest) {
                continue;
            }
            watch.objectives.push(WatchObjective {
                quest: quest.to_owned(),
                objective,
                global: g.index,
            });
        }
        watch
            .objectives
            .sort_by(|a, b| (&a.quest, a.objective).cmp(&(&b.quest, b.objective)));
        watch
    }

    /// [`StageWatch::new`] for a build: its index, and `data/endgame.txt`
    /// of its layer (`layer`: the folder holding `vault-mod.toml`) when it
    /// has one.
    pub fn read(index: &super::index::StoryIndex, layer: &std::path::Path) -> Self {
        let endings = std::fs::read(layer.join("data").join("endgame.txt"))
            .map(|b| parse_endgame(&b.iter().map(|&c| char::from(c)).collect::<String>()))
            .unwrap_or_default();
        Self::new(&index.quests, &index.globals, endings)
    }

    /// Every global the watch reads, in its order (quests, then endings,
    /// then objectives), each once.
    pub fn globals(&self) -> Vec<u32> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        let quests = self.quests.iter().flat_map(|q| {
            std::iter::once(q.stage)
                .chain(q.flags)
                .chain(q.done.iter().copied().filter(|g| *g != u32::MAX))
        });
        let endings = self.endings.iter().map(|e| e.global);
        let objectives = self.objectives.iter().map(|o| o.global);
        for g in quests.chain(endings).chain(objectives) {
            if seen.insert(g) {
                out.push(g);
            }
        }
        out
    }

    /// Adds the watch's globals to a probe's reads, after those it has,
    /// while the probe stays within [`emit::probe::MAX_VALUES`]; the
    /// number of globals left out (0 when all fit).
    pub fn extend_probe(&self, spec: &mut emit::probe::ProbeSpec) -> usize {
        let used = spec.globals.len()
            + spec.items.len()
            + spec.skills.len()
            + spec.areas.len()
            + spec.sets.iter().map(Vec::len).sum::<usize>()
            + spec.experience.iter().map(Vec::len).sum::<usize>()
            + spec.objects.iter().map(Vec::len).sum::<usize>()
            + spec.marks.iter().map(Vec::len).sum::<usize>()
            + spec.equipped.len()
            + spec.equips.iter().map(Vec::len).sum::<usize>()
            + spec.kills.iter().map(Vec::len).sum::<usize>();
        let mut room = emit::probe::MAX_VALUES.saturating_sub(used);
        let have: std::collections::BTreeSet<u32> = spec.globals.iter().copied().collect();
        let mut left_out = 0;
        for g in self.globals() {
            if have.contains(&g) {
                continue;
            }
            if room == 0 {
                left_out += 1;
                continue;
            }
            spec.globals.push(g);
            room -= 1;
        }
        left_out
    }
}

/// What one probe showed of one quest. A field is `None` when the probe
/// did not read its global.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuestSeen {
    /// The highest stage set (`None` also when it reads 0 and no done bit
    /// says stage 0 is set: 0 is the global's start value).
    pub stage: Option<i32>,
    /// The stages whose done bit is set (only when every done word was
    /// read and the stage list is known).
    pub done: Option<Vec<i32>>,
    pub running: Option<bool>,
    pub completed: Option<bool>,
    pub failed: Option<bool>,
}

/// An objective a probe saw shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectiveSeen {
    pub quest: String,
    pub objective: i32,
    /// Shown struck through.
    pub completed: bool,
}

/// One probe's stages, objectives and ending slides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageProbe {
    /// The press, from 1.
    pub probe: u32,
    /// The first step that reads this press.
    pub step: Option<String>,
    /// Quests with any state: a stage set, a done bit, a flag.
    pub quests: BTreeMap<String, QuestSeen>,
    pub objectives: Vec<ObjectiveSeen>,
    /// The `endgame.txt` rows (from 1) whose global holds their value: the
    /// slides the slideshow would show from this state.
    pub endings: Vec<usize>,
}

/// One ending slide a run earned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndingSeen {
    pub row: usize,
    pub art: String,
    pub narration: String,
}

/// What the whole run reached: the union over its probes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageReached {
    /// Per quest, every stage seen set (a done bit, or the highest stage).
    pub quests: BTreeMap<String, Vec<i32>>,
    /// Quests seen completed or failed (their flags global).
    pub completed: Vec<String>,
    pub failed: Vec<String>,
    /// `<Q>/<n>`: objectives seen shown, and seen completed.
    pub objectives_shown: Vec<String>,
    pub objectives_completed: Vec<String>,
    pub endings: Vec<EndingSeen>,
}

/// `stages.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageLog {
    pub schema: u32,
    pub scenario: String,
    /// The build's game id (`falloutnv`, `fallout3`).
    pub game: String,
    /// A played run (`"no_shortcuts": true`).
    pub played: bool,
    /// Globals the watch asked for, and how many the probe had no room
    /// for (their quests read as unknown).
    pub watched: usize,
    pub left_out: usize,
    pub probes: Vec<StageProbe>,
    pub reached: StageReached,
}

/// The first step label reading each probe press.
pub fn probe_labels(plan: &RunPlan) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for step in &plan.steps {
        for p in step.probe.into_iter().chain(step.before) {
            out.entry(p).or_insert_with(|| step.label.trim().to_owned());
        }
    }
    out
}

/// One quest as a complete probe read it.
fn quest_seen(q: &WatchQuest, read: &ProbeRead) -> QuestSeen {
    let mut seen = QuestSeen::default();
    let done_words: Option<Vec<i32>> = q
        .done
        .iter()
        .map(|g| read.globals.get(g).copied())
        .collect();
    if let Some(words) = done_words
        && !q.stages.is_empty()
        && !q.done.is_empty()
    {
        let mut done = Vec::new();
        for (k, stage) in q.stages.iter().enumerate() {
            let word = words
                .get(k / super::index::STAGE_BITS)
                .copied()
                .unwrap_or(0);
            if word & (1 << (k % super::index::STAGE_BITS)) != 0 {
                done.push(*stage);
            }
        }
        seen.done = Some(done);
    }
    if let Some(&value) = read.globals.get(&q.stage) {
        let zero_done = seen.done.as_ref().is_some_and(|d| d.contains(&0));
        if value != 0 || zero_done {
            seen.stage = Some(value);
        }
    }
    if let Some(&flags) = q.flags.as_ref().and_then(|g| read.globals.get(g)) {
        seen.running = Some(flags & QUEST_RUNNING != 0);
        seen.completed = Some(flags & QUEST_COMPLETED != 0);
        seen.failed = Some(flags & QUEST_FAILED != 0);
    }
    seen
}

fn has_state(seen: &QuestSeen) -> bool {
    seen.stage.is_some()
        || seen.done.as_ref().is_some_and(|d| !d.is_empty())
        || seen.running == Some(true)
        || seen.completed == Some(true)
        || seen.failed == Some(true)
}

/// The stage log of a run: per complete probe, the quests with any state,
/// the objectives shown and the ending slides whose condition holds, and
/// their union. Only what the probes read is reported: a quest whose
/// globals no probe read is absent, never guessed.
pub fn stage_log(
    scenario: &str,
    game: &str,
    played: bool,
    watch: &StageWatch,
    labels: &BTreeMap<u32, String>,
    evidence: &Evidence,
) -> StageLog {
    let mut log = StageLog {
        schema: STAGES_SCHEMA,
        scenario: scenario.to_owned(),
        game: game.to_owned(),
        played,
        watched: watch.globals().len(),
        ..StageLog::default()
    };
    let mut quests: BTreeMap<String, std::collections::BTreeSet<i32>> = BTreeMap::new();
    let mut completed = std::collections::BTreeSet::new();
    let mut failed = std::collections::BTreeSet::new();
    let mut shown = std::collections::BTreeSet::new();
    let mut struck = std::collections::BTreeSet::new();
    let mut endings = std::collections::BTreeSet::new();
    for (&press, read) in &evidence.probes {
        if !read.complete {
            continue;
        }
        let mut probe = StageProbe {
            probe: press,
            step: labels.get(&press).cloned(),
            ..StageProbe::default()
        };
        for q in &watch.quests {
            let seen = quest_seen(q, read);
            if !has_state(&seen) {
                continue;
            }
            let stages = quests.entry(q.quest.clone()).or_default();
            stages.extend(seen.stage);
            stages.extend(seen.done.iter().flatten().copied());
            if seen.completed == Some(true) {
                completed.insert(q.quest.clone());
            }
            if seen.failed == Some(true) {
                failed.insert(q.quest.clone());
            }
            probe.quests.insert(q.quest.clone(), seen);
        }
        for o in &watch.objectives {
            let Some(&value) = read.globals.get(&o.global) else {
                continue;
            };
            if value < OBJECTIVE_SHOWN {
                continue;
            }
            let done = value >= OBJECTIVE_COMPLETED;
            let key = format!("{}/{}", o.quest, o.objective);
            shown.insert(key.clone());
            if done {
                struck.insert(key);
            }
            probe.objectives.push(ObjectiveSeen {
                quest: o.quest.clone(),
                objective: o.objective,
                completed: done,
            });
        }
        for e in &watch.endings {
            if e.value != 0 && read.globals.get(&e.global) == Some(&e.value) {
                probe.endings.push(e.row);
                endings.insert(e.row);
            }
        }
        log.probes.push(probe);
    }
    log.reached = StageReached {
        quests: quests
            .into_iter()
            .map(|(q, s)| (q, s.into_iter().collect()))
            .collect(),
        completed: completed.into_iter().collect(),
        failed: failed.into_iter().collect(),
        objectives_shown: shown.into_iter().collect(),
        objectives_completed: struck.into_iter().collect(),
        endings: watch
            .endings
            .iter()
            .filter(|e| endings.contains(&e.row))
            .map(|e| EndingSeen {
                row: e.row,
                art: e.art.clone(),
                narration: e.narration.clone(),
            })
            .collect(),
    };
    log
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(message: &str) -> String {
        serde_json::json!({"level": "DEBUG", "fields": {"message": message}, "target": "vault_debug"})
            .to_string()
    }

    #[test]
    fn fight_rows_are_read_and_judged() {
        let stdout = concat!(
            "not json\n",
            r#"{"commands":9,"fights":[{"command_id":4,"result":"won","ticks":812,"rounds":3,"player_hp":31,"killed":[17,18]},"#,
            r#"{"command_id":7,"result":"died","ticks":90,"rounds":1,"player_hp":0,"killed":[]}]}"#,
            "\n"
        );
        let mut e = Evidence {
            fights: fights(stdout),
            ..Evidence::default()
        };
        assert_eq!(e.fights.len(), 2);
        assert_eq!(e.fights[&4].killed, vec![17, 18]);
        let (v, detail) = fight_row(4, None, false, &e);
        assert_eq!(v, Verdict::Pass, "{detail}");
        assert!(
            detail.contains("player HP 31") && detail.contains("2 killed"),
            "{detail}"
        );
        assert_eq!(
            fight_row(7, None, false, &e).0,
            Verdict::Fail,
            "a death fails"
        );
        assert_eq!(fight_row(7, Some("died"), false, &e).0, Verdict::Pass);
        assert_eq!(fight_row(4, Some("no_combat"), false, &e).0, Verdict::Fail);
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Pass);
        assert_eq!(fight_row(7, Some(FIGHT_ALIVE), false, &e).0, Verdict::Fail);
        e.fights.get_mut(&4).unwrap().result = "no_combat".into();
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Pass);
        assert_eq!(
            fight_row(4, None, false, &e).0,
            Verdict::Fail,
            "none started"
        );
        let hp = std::mem::replace(&mut e.fights.get_mut(&4).unwrap().player_hp, 0);
        for end_combat in [false, true] {
            assert_eq!(
                fight_row(4, Some(FIGHT_ALIVE), end_combat, &e).0,
                Verdict::Fail,
                "no fight is left because the player is dead"
            );
        }
        e.fights.get_mut(&4).unwrap().player_hp = hp;
        e.fights.get_mut(&4).unwrap().result = "timeout".into();
        assert_eq!(fight_row(4, Some(FIGHT_ALIVE), false, &e).0, Verdict::Fail);
        let (v, detail) = fight_row(4, Some(FIGHT_ALIVE), true, &e);
        assert_eq!(v, Verdict::Pass);
        assert!(detail.contains("asks to end combat"), "{detail}");
        assert_eq!(
            fight_row(7, Some(FIGHT_ALIVE), true, &e).0,
            Verdict::Fail,
            "a death still fails"
        );
        e.fights.clear();
        let (v, detail) = fight_row(4, None, false, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(detail.contains("no `fights` row"), "{detail}");
    }

    #[test]
    fn probe_lines_and_outcomes_are_read() {
        let text = [
            r#"{"level":"INFO","fields":{"message":"interactive map preview loaded","map":"maps/town.map","objects":3},"target":"x"}"#.to_owned(),
            r#"{"level":"INFO","fields":{"message":"debug command applied","command":"teleport"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"debug command refused","command":"spawn","error":"no such PID"},"target":"vault_debug"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"x"},"target":"y"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"program refused: bad word"},"target":"y"}"#.to_owned(),
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"scripts/q.int: mod script from layer \"mods/m\" refused at load (fallout2 + sfall table): 1 finding: merge conflict x1"},"target":"y"}"#.to_owned(),
            line("story-probe: probe 1 begin"),
            line("story-probe: map 1 150 0 20100"),
            line("story-probe: g 1 700 20"),
            line("story-probe: p 1 41 2"),
            line("story-probe: set 1 12 45 100"),
            line("story-probe: probe 1 end"),
            line("mojave: hello"),
            r#"{"level":"INFO","fields":{"message":"replay finished"},"target":"z"}"#.to_owned(),
        ]
        .join("\n");
        let e = read(&text, Some(0), false);
        assert!(e.finished);
        assert_eq!(e.maps_loaded, vec!["maps/town.map"]);
        assert_eq!(e.debug.len(), 2);
        assert!(!e.debug[0].0 && e.debug[1].0);
        // The program refused, and the script refused at load (also a
        // diagnostic).
        assert_eq!(e.refusals.len(), 2);
        assert!(e.refusals[1].1.contains("q.int"));
        assert_eq!(e.diagnostics.len(), 2);
        let p = &e.probes[&1];
        assert!(p.complete);
        assert_eq!(p.map, Some((150, 0, 20100)));
        assert_eq!(p.globals[&700], 20);
        assert_eq!(p.items[&41], 2);
        assert_eq!(p.sets, vec![(12, 45, 100)]);
        assert_eq!(e.mod_log, vec!["mojave: hello"]);
    }

    use super::super::index::{IndexMap, StoryIndex};
    use super::super::plan::{Candidate, StepPlan};
    use super::super::scenario::Compare;

    fn step(n: usize, check: Option<Check>) -> StepPlan {
        StepPlan {
            number: n,
            label: format!("{n:>2} s"),
            kind: "assert",
            sent: "sent".to_owned(),
            debug: Vec::new(),
            probe: Some(1),
            check,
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
            on_world_map: false,
            bots: Vec::new(),
            alive: None,
            open_query: None,
            reader_before: None,
            offered: None,
            goal: None,
            walk: None,
            teleports: Vec::new(),
        }
    }

    fn plan(steps: Vec<StepPlan>) -> RunPlan {
        RunPlan {
            lines: Vec::new(),
            made_up: std::collections::BTreeSet::default(),
            live: Vec::new(),
            probe: emit::probe::ProbeSpec::default(),
            start_map: "town".to_owned(),
            maps_asked: vec!["town".to_owned()],
            steps,
            probes: 1,
            debug_records: 0,
            elapsed_ms: 0,
        }
    }

    /// Probe 1: on map 150 hex 20100, GVAR 700 = 30, GVAR 701 = 0b1010,
    /// two of PID 41, areas 48 and 49 known and 0 not, the map's area 49, object 7
    /// shown, 8 hidden, 10 shown on elevation 1, 9 absent; probe 2 on map
    /// 151 in area 49; one refusal after the probes.
    #[test]
    fn a_probe_number_answered_again_keeps_the_first_answer() {
        let log = [
            "probe 1 begin",
            "probe 1 end",
            "probe 1 begin",
            "probe 1 end",
        ]
        .map(|t| line(&format!("story-probe: {t}")))
        .join("\n");
        let read = read(&log, Some(0), false);
        assert_eq!(read.probes[&1].line, 0);
        assert!(read.probes[&1].complete);
    }

    fn evidence() -> Evidence {
        let object = |found, pid, flags, elevation| ObjectRead {
            found,
            pid,
            flags,
            elevation,
            hex: 20_104,
        };
        let mut probes = BTreeMap::new();
        probes.insert(
            1,
            ProbeRead {
                map: Some((150, 0, 20100)),
                globals: [(700, 30), (701, 0b1010)].into_iter().collect(),
                items: [(41, 2)].into_iter().collect(),
                skills: BTreeMap::new(),
                sets: vec![(12, 20, 60)],
                experience: Vec::new(),
                areas: [(0, 0), (48, 1), (49, 1)].into_iter().collect(),
                area: Some(49),
                hour: None,
                equipped: [(890, 0), (41, NO_SLOT)].into_iter().collect(),
                equips: vec![(890, true, NO_SLOT, 0), (41, true, NO_SLOT, NO_SLOT)],
                kills: vec![(7, true)],
                interface: None,
                dialogue: None,
                hand: None,
                limbs: Some(0x04),
                objects: [
                    (7, object(true, 0x0100_0001, 0, 0)),
                    (8, object(true, 0x0100_0001, FLAG_HIDDEN | 0x10, 0)),
                    (9, object(false, 0, 0, -1)),
                    (10, object(true, 0x0100_0001, 0, 1)),
                ]
                .into_iter()
                .collect(),
                complete: true,
                line: 10,
            },
        );
        probes.insert(
            2,
            ProbeRead {
                map: Some((151, 0, 18000)),
                area: Some(49),
                areas: [(0, 0), (49, 1)].into_iter().collect(),
                complete: true,
                line: 12,
                ..ProbeRead::default()
            },
        );
        Evidence {
            exit_code: Some(0),
            finished: true,
            probes,
            refusals: vec![(20, "program refused".to_owned())],
            ..Evidence::default()
        }
    }

    fn index() -> StoryIndex {
        StoryIndex {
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
        }
    }

    fn verdicts(checks: Vec<Check>, e: &Evidence) -> Vec<Verdict> {
        let steps = checks
            .into_iter()
            .enumerate()
            .map(|(k, c)| step(k + 1, Some(c)))
            .collect();
        let rows = evaluate(&plan(steps), &index(), e);
        rows.iter().map(|r| r.verdict).collect()
    }

    #[test]
    fn every_assertion_passes_and_fails_as_its_evidence_says() {
        let e = evidence();
        let stage = |stage, compare, done| Check::QuestStage {
            quest: "Q".to_owned(),
            stage_global: 700,
            stage,
            compare,
            done,
        };
        let gvar = |value, compare, mask| Check::Gvar {
            name: "G".to_owned(),
            index: 701,
            value,
            compare,
            mask,
        };
        let map = |stem: &str, number| Check::Map {
            stem: stem.to_owned(),
            number,
        };
        let items = |count| Check::Inventory {
            item: "a.esm:000009".to_owned(),
            pid: 41,
            count,
        };
        let pass = vec![
            stage(30, Compare::Eq, None),
            stage(20, Compare::Ge, Some((701, 1, true))),
            stage(40, Compare::Lt, Some((701, 2, false))),
            gvar(0b1010, Compare::Eq, None),
            gvar(0b0010, Compare::Eq, Some(0b0011)),
            map("town", 150),
            items(2),
            Check::ZeroRefusals,
        ];
        let got = verdicts(pass, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Pass),
            "{got:?}"
        );
        assert_eq!(got.last(), Some(&Verdict::Pass), "the engine row");
        let fail = vec![
            stage(40, Compare::Eq, None),
            stage(30, Compare::Eq, Some((701, 0, true))),
            gvar(5, Compare::Eq, None),
            gvar(0, Compare::Eq, Some(0b1000)),
            map("bar", 151),
            items(3),
            Check::Unresolved("no such quest".to_owned()),
        ];
        let got = verdicts(fail, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Fail),
            "{got:?}"
        );
        // A message cannot be read back: unsupported, which fails the run.
        let got = verdicts(
            vec![Check::Message {
                text: "x".to_owned(),
            }],
            &e,
        );
        assert_eq!(got[0], Verdict::Unsupported);
        assert!(got[0].failed());
        // Refusals before the probe fail it; a missing probe fails all.
        let mut early = evidence();
        early.refusals = vec![(3, "refused".to_owned())];
        assert_eq!(
            verdicts(vec![Check::ZeroRefusals], &early)[0],
            Verdict::Fail
        );
        let mut none = evidence();
        none.probes.clear();
        assert_eq!(verdicts(vec![map("town", 150)], &none)[0], Verdict::Fail);
        // An engine that did not finish fails its own row.
        let mut short = evidence();
        short.finished = false;
        let rows = evaluate(&plan(Vec::new()), &index(), &short);
        assert_eq!(rows[0].verdict, Verdict::Fail);
    }

    fn candidate(reference: &str, map: &str, number: u32, id: u32) -> Candidate {
        Candidate {
            reference: reference.to_owned(),
            map: map.to_owned(),
            map_number: number,
            id: Ok(id),
            pid: Some(0x0100_0001),
            hex: 20_104,
            elevation: 0,
            presence: reference.contains('@'),
        }
    }

    #[test]
    fn visibility_area_and_travel_checks_read_their_probes() {
        let e = evidence();
        let looked = |candidates, hidden, near| Check::Visible {
            target: "a.esm:000001".to_owned(),
            candidates,
            hidden,
            near,
        };
        let visible = |candidates: Vec<Candidate>| looked(candidates, false, None);
        let original = |id| vec![candidate("a.esm:000001", "town", 150, id)];
        let known = |area, known| Check::AreaKnown {
            area,
            name: "A".to_owned(),
            known,
        };
        let travel = |area, entrance: Option<u32>, before, after| Check::Travel {
            area,
            name: "A".to_owned(),
            entrance: entrance.map(|n| super::super::plan::TravelEntrance {
                slot: 0,
                label: "Gate".to_owned(),
                map: Some(("bar".to_owned(), n)),
            }),
            before,
            after,
            orders: (10, 12),
        };
        let pass = vec![
            // The shown original on the player's map.
            visible(vec![candidate("a.esm:000001", "town", 150, 7)]),
            // A hidden copy beside a shown one: the shown one counts.
            visible(vec![
                candidate("a.esm:000001", "town", 150, 8),
                candidate("a.esm:000001@town", "town", 150, 7),
                candidate("a.esm:000001@bar", "bar", 151, 9),
            ]),
            // Near a hex; and not to be seen.
            looked(original(7), false, Some((20_104, 0))),
            looked(original(7), false, Some((20_104 + 1, 1))),
            looked(original(8), true, None),
            known(49, true),
            known(0, false),
            travel(49, Some(151), 1, 2),
            travel(49, None, 1, 2),
            // A satellite area (48) entered at its entrance, a map of the
            // area (49) it shares a window with.
            travel(48, Some(151), 1, 2),
        ];
        let got = verdicts(pass, &e);
        assert!(
            got[..got.len() - 1].iter().all(|v| *v == Verdict::Pass),
            "{got:?}"
        );
        let fail = vec![
            // Hidden: the presence copy written hidden that never shows.
            visible(vec![candidate("a.esm:000001@town", "town", 150, 8)]),
            // On another elevation than the player.
            visible(vec![candidate("a.esm:000001", "town", 150, 10)]),
            // Not in the world any more, which is not hidden either.
            visible(vec![candidate("a.esm:000001", "town", 150, 9)]),
            looked(original(9), true, None),
            // Seen, but too far away; and seen where it should be hidden.
            looked(original(7), false, Some((20_104 + 1, 0))),
            looked(original(7), true, None),
            // Placed only on another map.
            visible(vec![candidate("a.esm:000001", "bar", 151, 7)]),
            // The id holds an object of another PID.
            visible(vec![Candidate {
                pid: Some(0x0500_0009),
                ..candidate("a.esm:000001", "town", 150, 7)
            }]),
            known(49, false),
            known(0, true),
            // Not known before: the world map refuses it.
            travel(0, None, 1, 2),
            // Known, but the player is not on the entrance's map.
            travel(49, Some(150), 1, 2),
            // Known, but the map after is not in the area.
            travel(48, None, 1, 2),
        ];
        let rows = {
            let steps = fail
                .into_iter()
                .enumerate()
                .map(|(k, c)| step(k + 1, Some(c)))
                .collect();
            evaluate(&plan(steps), &index(), &e)
        };
        for row in &rows[..rows.len() - 1] {
            assert_eq!(row.verdict, Verdict::Fail, "{row:?}");
        }
        assert!(rows[0].detail.contains("HIDDEN"), "{}", rows[0].detail);
        assert!(rows[4].detail.contains("wanted at most 0 steps"));
        assert!(rows[5].detail.contains("wanted hidden"));
        assert!(
            rows[6].detail.contains("no placed entry"),
            "{}",
            rows[6].detail
        );
        assert!(rows[10].detail.contains("not known"), "{}", rows[10].detail);
        assert!(
            rows[12].detail.contains("not in the area"),
            "{}",
            rows[12].detail
        );
        // A travel that got onto no map says why, and that it is no proof
        // against the area's map: journeys that all ended beside the
        // circle, or orders that were all refused.
        let mut beside = evidence();
        beside.probes.get_mut(&2).unwrap().map = Some((-1, 1, 19700));
        let detail = |refused: Option<&str>, e: &mut Evidence| {
            for id in 9..=13 {
                e.outcomes.insert(
                    id,
                    Outcome {
                        op: "travel_to".to_owned(),
                        // The orders of another travel do not count.
                        refused: match id {
                            10..=12 => refused.map(str::to_owned),
                            _ => refused.is_none().then(|| "another".to_owned()),
                        },
                        ended: None,
                        stood: None,
                        storey: None,
                        map: None,
                    },
                );
            }
            let s = step(1, Some(travel(49, Some(151), 1, 2)));
            let row = evaluate(&plan(vec![s]), &index(), e).remove(0);
            assert_eq!(row.verdict, Verdict::Fail);
            assert!(row.detail.contains("never asked for"), "{}", row.detail);
            row.detail
        };
        let d = detail(None, &mut beside);
        assert!(d.contains("after 3 orders") && d.contains("beside"), "{d}");
        let d = detail(Some("no world map is open"), &mut beside);
        assert!(
            d.contains("all 3 orders were refused (no world map is open)") && !d.contains("beside"),
            "{d}"
        );
        // A travel whose exit teleport was refused fails on that.
        let mut refused = evidence();
        refused.debug = vec![(true, "teleport: no hex".to_owned())];
        let mut s = step(1, Some(travel(49, None, 1, 2)));
        s.debug = vec![0];
        let rows = evaluate(&plan(vec![s]), &index(), &refused);
        assert_eq!(rows[0].verdict, Verdict::Fail);
        assert!(rows[0].detail.contains("refused"));
    }

    #[test]
    fn equip_steps_and_assertions_read_the_slots() {
        let e = evidence();
        let equipped = |pid, equipped| Check::Equipped {
            item: "a.esm:000009".to_owned(),
            pid,
            equipped,
        };
        let got = verdicts(
            vec![
                equipped(890, true),
                equipped(41, false),
                equipped(890, false),
                equipped(41, true),
                // Not read at that probe.
                equipped(7, true),
            ],
            &e,
        );
        assert_eq!(
            got,
            vec![
                Verdict::Pass,
                Verdict::Pass,
                Verdict::Fail,
                Verdict::Fail,
                Verdict::Fail,
                Verdict::Pass
            ]
        );
        // Put on: 890 went on; 41 is carried twice (PID 41's count) but
        // stayed off; taking 890 off read nothing at that probe.
        let mut on = step(1, None);
        on.equip = Some((890, true));
        let mut stuck = step(2, None);
        stuck.equip = Some((41, true));
        let mut off = step(3, None);
        off.equip = Some((890, false));
        let rows = evaluate(&plan(vec![on, stuck, off]), &index(), &e);
        let got: Vec<Verdict> = rows.iter().map(|r| r.verdict).collect();
        assert_eq!(
            got,
            vec![Verdict::Pass, Verdict::Fail, Verdict::Fail, Verdict::Pass]
        );
        assert!(
            rows[0].detail.contains("worn (slot 0)"),
            "{}",
            rows[0].detail
        );
        assert!(
            rows[1].detail.contains("did not put it on"),
            "{}",
            rows[1].detail
        );
        assert!(
            rows[2].detail.contains("no probe output"),
            "{}",
            rows[2].detail
        );
        // Taken off: after reads no slot.
        let mut later = evidence();
        later
            .probes
            .get_mut(&1)
            .unwrap()
            .equips
            .push((890, false, 0, NO_SLOT));
        let mut off = step(1, None);
        off.equip = Some((890, false));
        let rows = evaluate(&plan(vec![off]), &index(), &later);
        assert_eq!(rows[0].verdict, Verdict::Pass, "{}", rows[0].detail);
    }

    #[test]
    fn actions_fail_on_refused_debug_commands_and_skills_short_of_their_value() {
        let mut e = evidence();
        e.debug = vec![
            (false, "teleport".to_owned()),
            (true, "spawn: no PID".to_owned()),
        ];
        let mut ok = step(1, None);
        ok.debug = vec![0];
        let mut refused = step(2, None);
        refused.debug = vec![1];
        let mut raised = step(3, None);
        raised.set = Some((12, 60));
        let mut short = step(4, None);
        short.set = Some((12, 80));
        let rows = evaluate(&plan(vec![ok, refused, raised, short]), &index(), &e);
        let got: Vec<Verdict> = rows.iter().map(|r| r.verdict).collect();
        assert_eq!(
            got,
            vec![
                Verdict::Done,
                Verdict::Fail,
                Verdict::Pass,
                Verdict::Fail,
                Verdict::Pass
            ]
        );
        let text = table("t", &rows);
        assert!(text.contains("FAIL: 2 of 4 checks failed"), "{text}");
        assert!(
            text.ends_with("checks failed\n") || text.contains("\nshortcuts: "),
            "{text}"
        );
    }

    #[test]
    fn experience_given_must_show_in_the_players_points() {
        let mut e = evidence();
        e.probes.get_mut(&1).unwrap().experience = vec![(0, 190_000, 20, 104)];
        let mut gift = step(1, None);
        gift.experience = Some(190_000);
        let rows = evaluate(&plan(vec![gift.clone()]), &index(), &e);
        assert_eq!(rows[0].verdict, Verdict::Pass);
        assert!(rows[0].detail.contains("level 20, 104 hit points"));
        e.probes.get_mut(&1).unwrap().experience = vec![(5, 5, 1, 28)];
        let rows = evaluate(&plan(vec![gift.clone()]), &index(), &e);
        assert_eq!(rows[0].verdict, Verdict::Fail);
        e.probes.get_mut(&1).unwrap().experience.clear();
        let rows = evaluate(&plan(vec![gift]), &index(), &e);
        assert_eq!(rows[0].verdict, Verdict::Fail);
    }

    /// A build's names for two quests, an objective each (and one of no
    /// quest), and three slide rows.
    fn stage_watch() -> StageWatch {
        use super::super::index::IndexGlobal;
        let names = [
            ("MF_QUEST_ALPHA_STAGE", 10),
            ("MF_QUEST_ALPHA_FLAGS", 11),
            ("MF_QUEST_ALPHA_DONE0", 12),
            ("MF_QUEST_ALPHA_PEND0", 13),
            ("MF_QUEST_ALPHA_OBJ10", 14),
            ("MF_QUEST_BETA_STAGE", 20),
            ("MF_QUEST_BETA_FLAGS", 21),
            ("MF_QUEST_BETA_DONE0", 22),
            ("MF_QUEST_BETA_OBJ5", 23),
            ("MF_QUEST_GHOST_OBJ1", 24),
            ("GVAR_OTHER", 30),
        ];
        let globals: BTreeMap<String, IndexGlobal> = names
            .iter()
            .map(|(n, i)| {
                (
                    (*n).to_owned(),
                    IndexGlobal {
                        index: *i,
                        initial: 0,
                    },
                )
            })
            .collect();
        let mut quests = super::super::index::quests_of(&globals);
        quests.get_mut("ALPHA").unwrap().stages = vec![0, 10, 20];
        quests.get_mut("BETA").unwrap().stages = vec![5, 50];
        let endings = parse_endgame(
            "# The endgame slides: global, value, art, narration\n40, 1, ends001, endn001\n\
             40, 2, ends002, endn002\n41, 1, ends001, endn003\nnot a row\n",
        );
        StageWatch::new(&quests, &globals, endings)
    }

    #[test]
    fn the_stage_watch_comes_from_the_build_names_and_fits_the_probe() {
        let watch = stage_watch();
        assert_eq!(
            watch
                .quests
                .iter()
                .map(|q| q.quest.as_str())
                .collect::<Vec<_>>(),
            ["ALPHA", "BETA"]
        );
        // GHOST has no stage global: not a quest of the build.
        assert_eq!(
            watch
                .objectives
                .iter()
                .map(|o| (o.quest.as_str(), o.objective, o.global))
                .collect::<Vec<_>>(),
            [("ALPHA", 10, 14), ("BETA", 5, 23)]
        );
        assert_eq!(watch.endings.len(), 3);
        assert_eq!(watch.endings[2].row, 3);
        assert_eq!(watch.endings[2].narration, "endn003");
        assert_eq!(
            watch.globals(),
            vec![10, 11, 12, 20, 21, 22, 40, 41, 14, 23]
        );
        let mut spec = emit::probe::ProbeSpec {
            globals: vec![11, 99],
            ..emit::probe::ProbeSpec::default()
        };
        assert_eq!(watch.extend_probe(&mut spec), 0);
        assert_eq!(
            spec.globals,
            vec![11, 99, 10, 12, 20, 21, 22, 40, 41, 14, 23]
        );
        // A probe with no room keeps what it has and counts the rest.
        let mut full = emit::probe::ProbeSpec {
            items: (0..emit::probe::MAX_VALUES as u32 - 2).collect(),
            ..emit::probe::ProbeSpec::default()
        };
        assert_eq!(watch.extend_probe(&mut full), 8);
        assert_eq!(full.globals, vec![10, 11]);
    }

    #[test]
    fn a_stage_log_reports_only_what_the_probes_read() {
        let watch = stage_watch();
        let read = |complete: bool, globals: &[(u32, i32)]| ProbeRead {
            complete,
            globals: globals.iter().copied().collect(),
            ..ProbeRead::default()
        };
        let mut e = Evidence::default();
        // Probe 1: nothing started; ALPHA's stage 0 is done (bit 0).
        e.probes.insert(
            1,
            read(
                true,
                &[(10, 0), (11, 0), (12, 0b1), (20, 0), (40, 0), (41, 0)],
            ),
        );
        // Probe 2: ALPHA at 20 (stages 0 and 20 done), running, its
        // objective shown; BETA completed, its objective struck; slide 2.
        e.probes.insert(
            2,
            read(
                true,
                &[
                    (10, 20),
                    (11, 0x01),
                    (12, 0b101),
                    (14, 1),
                    (20, 50),
                    (21, 0x02),
                    (23, 2),
                    (40, 2),
                    (41, 0),
                ],
            ),
        );
        // Probe 3 never finished: not read.
        e.probes.insert(3, read(false, &[(41, 1)]));
        let labels = BTreeMap::from([(2, "7 at the end".to_owned())]);
        let log = stage_log("t", "falloutnv", true, &watch, &labels, &e);
        assert_eq!(log.schema, STAGES_SCHEMA);
        assert!(log.played);
        assert_eq!(log.watched, 10);
        assert_eq!(log.probes.len(), 2);
        let first = &log.probes[0].quests["ALPHA"];
        assert_eq!(first.stage, Some(0), "stage 0 shows by its done bit");
        assert_eq!(first.done, Some(vec![0]));
        assert!(!log.probes[0].quests.contains_key("BETA"), "no state");
        let second = &log.probes[1];
        assert_eq!(second.step.as_deref(), Some("7 at the end"));
        assert_eq!(second.quests["ALPHA"].done, Some(vec![0, 20]));
        assert_eq!(second.quests["ALPHA"].running, Some(true));
        // BETA's done word was not read: its done stages are unknown.
        assert_eq!(second.quests["BETA"].done, None);
        assert_eq!(second.quests["BETA"].completed, Some(true));
        assert_eq!(second.endings, vec![2]);
        assert_eq!(log.reached.quests["ALPHA"], vec![0, 20]);
        assert_eq!(log.reached.quests["BETA"], vec![50]);
        assert_eq!(log.reached.completed, vec!["BETA"]);
        assert_eq!(log.reached.objectives_shown, vec!["ALPHA/10", "BETA/5"]);
        assert_eq!(log.reached.objectives_completed, vec!["BETA/5"]);
        assert_eq!(
            log.reached.endings,
            vec![EndingSeen {
                row: 2,
                art: "ends002".to_owned(),
                narration: "endn002".to_owned()
            }]
        );
        // The file reads back.
        let text = serde_json::to_string(&log).unwrap();
        let back: StageLog = serde_json::from_str(&text).unwrap();
        assert_eq!(back, log);
        // An older evidence.json (no later fields) still reads.
        let old: Evidence =
            serde_json::from_str(r#"{"probes": {"4": {"complete": true, "globals": {"10": 3}}}}"#)
                .unwrap();
        assert_eq!(old.probes[&4].globals[&10], 3);
    }

    fn walked(before: u32, after: u32, stem: Option<&str>) -> StepPlan {
        let mut s = step(1, None);
        s.kind = "exit";
        s.sent = "walk onto the exit grid".to_owned();
        s.before = Some(before);
        s.probe = Some(after);
        s.walk = Some(super::super::plan::Walk {
            before,
            after,
            exit_hex: 20300,
            to_map: if stem.is_some() { 151 } else { -1 },
            to_stem: stem.map(str::to_owned),
            to_elevation: 0,
        });
        s
    }

    fn read_at(map: i32, elevation: i32, hex: i32, mode: i32) -> ProbeRead {
        ProbeRead {
            map: Some((map, elevation, hex)),
            interface: Some((false, mode)),
            complete: true,
            ..ProbeRead::default()
        }
    }

    #[test]
    fn a_played_walk_is_judged_by_the_map_it_ended_on() {
        let index = StoryIndex {
            maps: vec![
                IndexMap {
                    stem: "town".to_owned(),
                    number: 150,
                    file: String::new(),
                },
                IndexMap {
                    stem: "bar".to_owned(),
                    number: 151,
                    file: String::new(),
                },
            ],
            ..StoryIndex::default()
        };
        let mut e = Evidence::default();
        e.probes.insert(1, read_at(150, 0, 20100, 0x2));
        // The walk led to `bar`.
        e.probes.insert(2, read_at(151, 0, 18002, 0x2));
        let (v, text) = walk_row(&walked(1, 2, Some("bar")), &index, &e).unwrap();
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(text.contains("`bar`") && text.contains("18002"), "{text}");
        // It did not: the player stands where the walk ended.
        e.probes.insert(2, read_at(150, 0, 20250, 0x2));
        let (v, text) = walk_row(&walked(1, 2, Some("bar")), &index, &e).unwrap();
        assert_eq!(v, Verdict::Fail);
        assert!(
            text.contains("did not change the map")
                && text.contains("hex 20250")
                && text.contains("`town`")
                && text.contains("started at hex 20100"),
            "{text}"
        );
        // The engine's own word on the walk is added to the failure.
        let stopped = read(
            &[
                r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":5,"op":"walk","outcome":"done"},"target":"x"}"#,
                r#"{"level":"INFO","fields":{"message":"bot approach ended","command_id":5,"op":"walk","goal":20300,"result":"stopped"},"target":"x"}"#,
                r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":6,"op":"interact","outcome":"refused","reason":"a dialogue is open"},"target":"x"}"#,
            ]
            .join("\n"),
            Some(0),
            false,
        );
        assert_eq!(stopped.outcomes[&5].ended.as_deref(), Some("stopped"));
        assert_eq!(
            stopped.outcomes[&6].refused.as_deref(),
            Some("a dialogue is open")
        );
        let mut with_outcome = walked(1, 2, Some("bar"));
        with_outcome.command = Some(5);
        let mut heard = e.clone();
        heard.outcomes = stopped.outcomes;
        let (_, text) = walk_row(&with_outcome, &index, &heard).unwrap();
        assert!(text.contains("walk ended `stopped`"), "{text}");
        // To the town map: the screen's mode bit is the change.
        let to_town = walked(1, 2, None);
        assert_eq!(walk_row(&to_town, &index, &e).unwrap().0, Verdict::Fail);
        e.probes.insert(2, read_at(150, 0, 20250, 0x2 | 0x1));
        assert_eq!(walk_row(&to_town, &index, &e).unwrap().0, Verdict::Pass);
        // No read after: the walk cannot be judged, which fails.
        e.probes.remove(&2);
        let (v, text) = walk_row(&to_town, &index, &e).unwrap();
        assert_eq!(v, Verdict::Fail);
        assert!(text.contains("cannot be judged"), "{text}");
        // A step without a walk is none of its business.
        assert!(walk_row(&step(1, None), &index, &e).is_none());
        // The table rows carry it: the failure replaces a DONE.
        let rows = evaluate(&plan(vec![to_town]), &index, &e);
        assert_eq!(rows[0].verdict, Verdict::Fail);
    }

    fn index_of_towns() -> StoryIndex {
        StoryIndex {
            maps: vec![
                IndexMap {
                    stem: "town".to_owned(),
                    number: 150,
                    file: String::new(),
                },
                IndexMap {
                    stem: "bar".to_owned(),
                    number: 151,
                    file: String::new(),
                },
            ],
            ..StoryIndex::default()
        }
    }

    fn input_step(kind: &'static str, before: u32) -> StepPlan {
        let mut s = step(1, None);
        s.kind = kind;
        s.sent = if kind == "key" {
            "key F1"
        } else {
            "click at (1, 1)"
        }
        .to_owned();
        s.before = Some(before);
        s.probe = None;
        s
    }

    #[test]
    fn unanswered_probes_end_the_run_failed_with_their_count_and_the_first() {
        let index = index_of_towns();
        let mut walk = input_step("key", 3);
        walk.label = "7 Done in the editor".to_owned();
        let mut p = plan(vec![walk]);
        p.probes = 5;
        let mut e = Evidence::default();
        // Probes 1 and 2 answered, the rest silent.
        for n in 1..=2 {
            e.probes.insert(n, read_at(150, 0, 20100, 0x2));
        }
        e.exit_code = Some(0);
        e.finished = true;
        let rows = evaluate(&p, &index, &e);
        let last = rows.last().unwrap();
        assert_eq!(last.kind, "probes");
        assert_eq!(last.verdict, Verdict::Fail);
        assert!(
            last.detail
                .starts_with("3 of 5 probes were not answered, the first is probe 3 (step 7 Done"),
            "{}",
            last.detail
        );
        assert!(
            last.detail.contains("did not run the probe"),
            "{}",
            last.detail
        );
        // The engine's own word for it, where it said one.
        e.diagnostics
            .push("hook script 17: dynamic string storage limit exceeded; unloaded".to_owned());
        let rows = evaluate(&p, &index, &e);
        assert!(
            rows.last()
                .unwrap()
                .detail
                .contains("dynamic string storage limit exceeded"),
            "{}",
            rows.last().unwrap().detail
        );
        // An incomplete read does not count as an answer.
        e.probes.get_mut(&2).unwrap().complete = false;
        let rows = evaluate(&p, &index, &e);
        assert!(rows.last().unwrap().detail.starts_with("4 of 5"));
        // Every probe answered: no row.
        for n in 1..=5 {
            e.probes.insert(n, read_at(150, 0, 20100, 0x2));
        }
        let rows = evaluate(&p, &index, &e);
        assert!(rows.iter().all(|r| r.kind != "probes"));
    }

    #[test]
    fn a_key_click_or_walk_with_the_world_map_open_fails() {
        let index = index_of_towns();
        let mut e = Evidence::default();
        e.probes.insert(
            1,
            ProbeRead {
                interface: Some((false, 0x1)),
                complete: true,
                ..ProbeRead::default()
            },
        );
        for kind in ["key", "click", "walk"] {
            let mut s = input_step(kind, 1);
            let (v, text) = step_row(&s, &index, &e).expect("a failure");
            assert_eq!(v, Verdict::Fail, "{kind}");
            assert!(text.contains("a world or town map is open"), "{text}");
            // A step that says it is meant for the world map is its own.
            s.on_world_map = true;
            assert!(step_row(&s, &index, &e).is_none(), "{kind}");
        }
    }

    #[test]
    fn a_key_click_or_walk_with_the_game_menu_open_fails() {
        let index = index_of_towns();
        let mut e = Evidence::default();
        let read = |disabled: bool, mode: i32| ProbeRead {
            interface: Some((disabled, mode)),
            complete: true,
            ..ProbeRead::default()
        };
        for (kind, sent) in [
            ("key", "key KeyI"),
            ("click", "click at (220, 70)"),
            ("walk", "walk to hex 20000"),
        ] {
            let mut s = input_step(kind, 1);
            s.sent = sent.to_owned();
            // The options screen (Escape on the map) and sfall's own bit.
            for mode in [0x2 | 0x80, 0x2 | 0x8] {
                e.probes.insert(1, read(false, mode));
                let (v, text) = step_row(&s, &index, &e).expect("a failure");
                assert_eq!(v, Verdict::Fail, "{sent}");
                assert!(text.contains("game menu was open"), "{text}");
                assert!(text.starts_with(sent), "{text}");
            }
            // Closed: the walk says nothing, the others as they were.
            e.probes.insert(1, read(false, 0x2));
            assert!(step_row(&s, &index, &e).is_none());
        }
        // An Escape is the menu's own to close.
        let mut escape = input_step("key", 1);
        escape.sent = "key Escape".to_owned();
        e.probes.insert(1, read(false, 0x2 | 0x80));
        assert!(step_row(&escape, &index, &e).is_none());
    }

    #[test]
    fn a_key_or_click_is_never_failed_by_the_interface_read_alone() {
        let index = index_of_towns();
        let mut e = Evidence::default();
        let read = |disabled: bool, mode: i32| ProbeRead {
            interface: Some((disabled, mode)),
            complete: true,
            ..ProbeRead::default()
        };
        for (kind, sent) in [
            ("key", "key F1"),
            ("key", "key Enter"),
            ("key", "key Escape"),
            ("click", "click at (12, 20)"),
            ("click", "drag from (1, 2) to (3, 4)"),
        ] {
            let mut s = input_step(kind, 1);
            s.sent = sent.to_owned();
            // The interface off and no screen in the mode bits: the engine's
            // character editor looks like this and takes keys and clicks.
            for mode in [0x2, 0x2 | 0x40 | 0x800] {
                e.probes.insert(1, read(true, mode));
                let (v, text) = step_row(&s, &index, &e).expect("a row that says so");
                assert_eq!(v, Verdict::Done, "{sent}: {text}");
                assert!(
                    text.contains("switched off") && text.contains("cannot tell"),
                    "{text}"
                );
                assert!(text.starts_with(sent), "{text}");
            }
            // A screen or a dialogue in front takes its own input.
            e.probes.insert(1, read(true, 0x2 | 0x1000));
            assert!(step_row(&s, &index, &e).is_none());
            e.probes.insert(1, read(true, 0x2 | 0x4));
            assert!(step_row(&s, &index, &e).is_none());
            // The interface on: as it always was.
            e.probes.insert(1, read(false, 0x2));
            assert!(step_row(&s, &index, &e).is_none());
        }
        // No read (the hook did not run on that screen): nothing is said.
        e.probes.clear();
        assert!(step_row(&input_step("key", 1), &index, &e).is_none());
        e.probes.insert(
            1,
            ProbeRead {
                interface: Some((true, 0x2)),
                ..ProbeRead::default()
            },
        );
        assert!(
            step_row(&input_step("key", 1), &index, &e).is_none(),
            "an incomplete read is no evidence"
        );
        // The table row stays done, with the words, and the run passes.
        e.probes.insert(1, read(true, 0x2));
        let rows = evaluate(&plan(vec![input_step("click", 1)]), &index, &e);
        assert_eq!(rows[0].verdict, Verdict::Done);
        assert!(rows[0].detail.contains("cannot tell"), "{}", rows[0].detail);
    }

    #[test]
    fn a_talk_refused_for_an_open_dialogue_is_judged_by_who_is_talking() {
        let mut index = index_of_towns();
        index.references.push(super::super::index::IndexRef {
            reference: "a.esm:000009".to_owned(),
            editor_id: None,
            base_editor_id: None,
            map: "town".to_owned(),
            elevation: 0,
            hex: 20100,
            object_id: Some(77),
            pid: None,
            kind: "critter".to_owned(),
            hidden: false,
            presence_of: None,
        });
        index.start_map = "town".to_owned();
        index.logic_only = true;
        let mut talk = input_step("talk", 1);
        talk.sent = "talk `a.esm:000001`".to_owned();
        talk.target = Some((55, "a.esm:000001".to_owned()));
        talk.command = Some(9);
        let mut e = Evidence::default();
        e.outcomes.insert(
            9,
            Outcome {
                op: "interact".to_owned(),
                refused: Some("a dialogue is open".to_owned()),
                ended: None,
                stood: None,
                storey: None,
                map: None,
            },
        );
        let with = |object: u32| ProbeRead {
            dialogue: Some(object),
            complete: true,
            ..ProbeRead::default()
        };
        e.probes.insert(1, with(55));
        let (v, text) = step_row(&talk, &index, &e).unwrap();
        assert_eq!(v, Verdict::Pass);
        assert!(
            text.contains("already talking (the person began it)"),
            "{text}"
        );
        e.probes.insert(1, with(77));
        let (v, text) = step_row(&talk, &index, &e).unwrap();
        assert_eq!(v, Verdict::Fail);
        assert!(
            text.contains("`a.esm:000009`") && text.contains("not with `a.esm:000001`"),
            "{text}"
        );
        // The other person the step names is as good, a third is not.
        talk.other = Some((77, "a.esm:000009".to_owned()));
        let (v, text) = step_row(&talk, &index, &e).unwrap();
        assert_eq!(v, Verdict::Pass);
        assert!(
            text.contains("already talking with `a.esm:000009`"),
            "{text}"
        );
        e.probes.insert(1, with(78));
        let (v, text) = step_row(&talk, &index, &e).unwrap();
        assert_eq!(v, Verdict::Fail);
        assert!(text.contains("object 78"), "{text}");
        // No dialogue open, or another refusal, or an accepted talk: as before.
        e.probes.insert(1, with(0));
        assert!(step_row(&talk, &index, &e).is_none());
        e.probes.insert(1, with(55));
        e.outcomes.get_mut(&9).unwrap().refused = Some("object 5 is gone".to_owned());
        assert!(step_row(&talk, &index, &e).is_none());
        e.outcomes.get_mut(&9).unwrap().refused = None;
        assert!(step_row(&talk, &index, &e).is_none());
    }

    #[test]
    fn an_hour_is_inside_or_outside_its_range() {
        let pass = |t, from, to| hour_row(t, from, to).0 == Verdict::Pass;
        // Inside and outside; `from` belongs to the range, `to` does not.
        assert!(pass(1430, 9, 17));
        assert!(!pass(830, 9, 17) && !pass(1800, 9, 17));
        assert!(pass(900, 9, 17) && pass(1659, 9, 17));
        assert!(!pass(859, 9, 17) && !pass(1700, 9, 17));
        // Over midnight.
        for t in [2000, 2359, 0, 759] {
            assert!(pass(t, 20, 8), "{t}");
        }
        for t in [800, 1200, 1959] {
            assert!(!pass(t, 20, 8), "{t}");
        }
        // The ends of the day.
        assert!(pass(0, 0, 24) && pass(2359, 0, 24));
        assert_eq!(
            hour_row(5, 1, 2).1,
            "it is 00:05, wanted from 1 to before 2"
        );
        // The probe's own line.
        let spec = emit::probe::ProbeSpec {
            hour: true,
            ..emit::probe::ProbeSpec::default()
        };
        assert!(emit::probe::probe_program(&spec).is_ok());
        assert!(matches!(
            emit::probe::parse_line("h 2 1430"),
            Some(ProbeLine::Hour {
                press: 2,
                time: 1430
            })
        ));
    }

    #[test]
    fn a_reader_entry_must_be_offered_and_must_not_leave_a_walk_stuck() {
        let index = index_of_towns();
        let outcome = |id: u64, why: &str| {
            format!(
                r#"{{"level":"INFO","fields":{{"message":"bot outcome","command_id":{id},"op":"reader_entry","outcome":"refused","reason":"{why}"}},"target":"x"}}"#
            )
        };
        let open = read(
            &outcome(9, "no number key chooses reader entry 98"),
            Some(0),
            false,
        );
        let shut = read(&outcome(9, "no reader is open"), Some(0), false);
        let mut entry = input_step("reader", 1);
        entry.open_query = Some(9);
        entry.before = None;
        let mut walk = input_step("walk", 3);
        walk.before = None;
        walk.label = "3 away".to_owned();
        let wait = input_step("wait", 2);
        let steps = vec![entry.clone(), wait, walk];
        // Still open in front of a walk: the key did not do what it should.
        let rows = evaluate(&plan(steps.clone()), &index, &open);
        assert_eq!(rows[0].verdict, Verdict::Fail, "{}", rows[0].detail);
        assert!(rows[0].detail.contains("3 away"), "{}", rows[0].detail);
        let rows = evaluate(&plan(steps), &index, &shut);
        assert_eq!(rows[0].verdict, Verdict::Done, "{}", rows[0].detail);
        // Open with a `close` next is how a reader is read.
        let close = input_step("close", 2);
        let rows = evaluate(&plan(vec![entry.clone(), close]), &index, &open);
        assert_eq!(rows[0].verdict, Verdict::Done, "{}", rows[0].detail);
        // A named entry whose global does not show it.
        entry.before = Some(1);
        entry.offered = Some(super::super::plan::Offered {
            reader: "r1-1".to_owned(),
            label: "Insert the chip".to_owned(),
            global: 7,
            min: 1,
        });
        let mut e = shut.clone();
        e.probes.entry(1).or_default().globals.insert(7, 0);
        let row = &evaluate(&plan(vec![entry.clone()]), &index, &e)[0];
        assert_eq!(row.verdict, Verdict::Fail, "{}", row.detail);
        assert!(row.detail.contains("Insert the chip"), "{}", row.detail);
        e.probes.entry(1).or_default().globals.insert(7, 1);
        let row = &evaluate(&plan(vec![entry]), &index, &e)[0];
        assert_eq!(row.verdict, Verdict::Done, "{}", row.detail);
    }

    #[test]
    fn a_step_under_an_open_reader_fails() {
        let index = index_of_towns();
        let answer = |why: &str| {
            format!(
                r#"{{"level":"INFO","fields":{{"message":"bot outcome","command_id":9,"op":"reader_entry","outcome":"refused","reason":"{why}"}},"target":"x"}}"#
            )
        };
        for kind in ["walk", "exit", "use", "equip"] {
            let mut step = input_step(kind, 1);
            step.reader_before = Some(9);
            step.before = None;
            let open = read(
                &answer("no number key chooses reader entry 98"),
                Some(0),
                false,
            );
            let row = &evaluate(&plan(vec![step.clone()]), &index, &open)[0];
            assert_eq!(row.verdict, Verdict::Fail, "{kind}: {}", row.detail);
            assert!(row.detail.starts_with("a reader is open"), "{}", row.detail);
            let shut = read(&answer("no reader is open"), Some(0), false);
            let row = &evaluate(&plan(vec![step]), &index, &shut)[0];
            assert!(!row.detail.contains("reader"), "{kind}: {}", row.detail);
        }
    }

    #[test]
    fn a_done_needs_the_engines_yes() {
        let index = index_of_towns();
        // The engine's own lines of a walk stopped on the way and of a
        // talk it refused (New Vegas, `nsb_34`).
        let log = [
            r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":5,"op":"walk","outcome":"done"},"target":"x"}"#,
            r#"{"level":"INFO","fields":{"message":"bot approach ended","command_id":5,"op":"walk","goal":26002,"result":"stopped","hex":20100,"elevation":0,"map":"a.map"},"target":"x"}"#,
            r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":9,"op":"interact","verb":"talk","outcome":"refused","reason":"invalid world state: interaction target is unreachable"},"target":"x"}"#,
            r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":12,"op":"dialogue","outcome":"refused","reason":"no dialogue is open"},"target":"x"}"#,
        ]
        .join("\n");
        let e = read(&log, Some(0), false);
        let walk = |number, bot| {
            let mut s = input_step("walk", number);
            s.bots = vec![bot];
            s.before = None;
            s.goal = Some(super::super::plan::WalkGoal {
                hex: 26002,
                elevation: 0,
                may_stop: false,
                taken: None,
            });
            s
        };
        let mut talk = input_step("talk", 2);
        talk.bots = vec![9];
        talk.before = None;
        let mut press = input_step("dialogue", 3);
        press.bots = vec![12];
        press.before = None;
        press.sent = super::super::plan::ESCAPE_SENT.to_owned();
        let mut choice = press.clone();
        choice.sent = "dialogue option 1".to_owned();
        let p = plan(vec![walk(1, 5), talk, press, choice]);
        let rows = evaluate(&p, &index, &e);
        assert_eq!(rows[0].verdict, Verdict::Fail, "{}", rows[0].detail);
        assert!(
            rows[0].detail.contains("`stopped`") && rows[0].detail.contains("hex 20100"),
            "{}",
            rows[0].detail
        );
        assert_eq!(rows[1].verdict, Verdict::Fail, "{}", rows[1].detail);
        assert!(rows[1].detail.contains("unreachable"), "{}", rows[1].detail);
        // An Escape for a talk that had ended passes and says so; an option
        // the engine refused is no DONE.
        assert_eq!(rows[2].verdict, Verdict::Pass, "{}", rows[2].detail);
        assert!(
            rows[2].detail.contains("already ended"),
            "{}",
            rows[2].detail
        );
        assert_eq!(rows[3].verdict, Verdict::Fail, "{}", rows[3].detail);

        // A stop that is wanted, and one a fight made.
        let mut wanted = walk(1, 5);
        wanted.goal.as_mut().unwrap().may_stop = true;
        assert_eq!(
            evaluate(&plan(vec![wanted]), &index, &e)[0].verdict,
            Verdict::Done
        );
        let mut fight = fight_step("fight");
        fight.fight = Some((30, None, false));
        let broken = plan(vec![walk(1, 5), fight]);
        let mut fought = e.clone();
        let mut record = Fight {
            result: "no_combat".to_owned(),
            ..Fight::default()
        };
        fought.fights.insert(30, record.clone());
        let row = &evaluate(&broken, &index, &fought)[0];
        assert_eq!(row.verdict, Verdict::Fail, "{}", row.detail);
        assert!(
            row.detail.contains("stopped at hex 20100") && row.detail.contains("no fight"),
            "{}",
            row.detail
        );
        record.result = "won".to_owned();
        record.rounds = 2;
        fought.fights.insert(30, record);
        let row = &evaluate(&broken, &index, &fought)[0];
        assert_eq!(row.verdict, Verdict::Done);
        assert!(
            row.detail.contains("a fight broke it off"),
            "{}",
            row.detail
        );
        // Beside a taken hex: passes and says so; two hexes off does not.
        let mut heard = e.clone();
        let beside = vault_formats::HexGrid::neighbor(26002, 0).unwrap().unwrap();
        heard.outcomes.get_mut(&5).unwrap().stood = Some(beside);
        let mut taken = walk(1, 5);
        taken.goal.as_mut().unwrap().taken = Some("`a.esm:000001`".to_owned());
        let row = &evaluate(&plan(vec![taken.clone()]), &index, &heard)[0];
        assert_eq!(row.verdict, Verdict::Done, "{}", row.detail);
        assert!(
            row.detail.contains("beside the goal `a.esm:000001`"),
            "{}",
            row.detail
        );
        assert_eq!(
            evaluate(&plan(vec![taken]), &index, &e)[0].verdict,
            Verdict::Fail
        );
        // Another storey than the plan's passes only when he has left the
        // one the approach before ended on: a guess of the plan is no stair.
        let mut floors = e.clone();
        let mut at = |id: u64, storey: i32, map: &str, how: &str| {
            let o = floors.outcomes.entry(id).or_default();
            (o.storey, o.map) = (Some(storey), Some(map.to_owned()));
            o.ended = Some(how.to_owned());
        };
        at(4, 1, "A.SAV", "arrived");
        at(5, 1, "A.SAV", "stopped");
        let row = |e: &Evidence| evaluate(&plan(vec![walk(1, 5)]), &index, e).remove(0);
        let stood = row(&floors);
        assert_eq!(stood.verdict, Verdict::Fail, "{}", stood.detail);
        for (id, storey, map) in [(4, 0, "A.SAV"), (4, 1, "B.SAV")] {
            let mut moved = floors.clone();
            let o = moved.outcomes.get_mut(&id).unwrap();
            (o.storey, o.map) = (Some(storey), Some(map.to_owned()));
            let left = row(&moved);
            assert_eq!(left.verdict, Verdict::Done, "{}", left.detail);
            assert!(left.detail.contains("another elevation"));
        }
        // Walked again, and there.
        heard.outcomes.insert(
            20,
            Outcome {
                op: "walk".to_owned(),
                refused: None,
                ended: Some("arrived".to_owned()),
                stood: Some(26002),
                storey: None,
                map: None,
            },
        );
        let rows = evaluate(&plan(vec![walk(1, 5), walk(2, 20)]), &index, &heard);
        assert_eq!(rows[0].verdict, Verdict::Done, "{}", rows[0].detail);
        assert_eq!(rows[1].verdict, Verdict::Done, "{}", rows[1].detail);
    }

    #[test]
    fn a_death_fails_its_step_and_ends_the_run() {
        let line = |fields: &str| format!(r#"{{"level":"INFO","fields":{{{fields}}}}}"#);
        let map = line(r#""message":"interactive map preview loaded","map":"maps/a.map""#);
        let hp = |id: u64, hp: i32| {
            line(&format!(
                r#""message":"fight finished","command_id":{id},"player_hp":{hp}"#
            ))
        };
        let hurt = line(r#""message":"story-probe: hurt Securitron""#);
        // Three steps (a fight, a walk, a wait) with their closing
        // questions at records 10, 20 and 30; the death shows in a step's
        // own fight record or at its question.
        for (dead_at, step) in [(8, 0), (20, 1), (30, 2)] {
            let mut log = format!("{map}\n{hurt}\n");
            for id in [10, 20, 30] {
                if id > dead_at {
                    log.push_str(&format!("{}\n", hp(dead_at, 0)));
                    break;
                }
                log.push_str(&format!("{}\n", hp(id, if id == dead_at { 0 } else { 40 })));
            }
            let e = read(&log, Some(0), false);
            let death = e.died.as_ref().unwrap();
            assert_eq!(death.command, dead_at);
            assert_eq!(death.said(), "the player died, last hit by Securitron");
            let asked = [10, 20, 30].into_iter().map(Some);
            assert_eq!(dying_step(asked, death.command), Some(step), "{dead_at}");
        }
        // A living player, and no player before the first map.
        assert!(
            read(&format!("{map}\n{}", hp(10, 1)), Some(0), false)
                .died
                .is_none()
        );
        assert!(read(&hp(10, 0), Some(0), false).died.is_none());
        assert_eq!(live_line(&hp(10, 0)), Some(LiveLine::Died));
    }

    #[test]
    fn rows_after_a_death_say_so_and_the_probes_row_names_it() {
        let index = index_of_towns();
        let mut fight = fight_step("fight");
        fight.number = 3;
        fight.label = " 3 fight".to_owned();
        let after = input_step("key", 3);
        let mut p = plan(vec![fight, after]);
        p.probes = 4;
        let mut e = fought("died", vec![]);
        e.fights.get_mut(&4).unwrap().player_hp = 0;
        e.fights.get_mut(&4).unwrap().result = "no_combat".to_owned();
        let rows = evaluate(&p, &index, &e);
        assert!(!rows[0].detail.contains("is dead"), "{}", rows[0].detail);
        assert!(
            rows[1].detail.ends_with("the player is dead since step 3"),
            "{}",
            rows[1].detail
        );
        let last = rows.last().unwrap();
        assert_eq!(last.kind, "probes");
        assert_eq!(last.verdict, Verdict::Fail);
        assert!(
            last.detail.contains("the player is dead since step 3"),
            "{}",
            last.detail
        );
    }

    #[test]
    fn a_map_nobody_asked_for_is_named_in_the_row_of_the_step_it_followed() {
        let index = index_of_towns();
        let mut first = input_step("key", 1);
        first.probe = Some(2);
        let mut second = input_step("key", 3);
        second.probe = Some(4);
        let mut p = plan(vec![first, second]);
        p.probes = 4;
        // `town` is asked for; `cave0` loaded after probe 2, before 3.
        let e = Evidence {
            map_loads: vec![
                ("maps/town.map".to_owned(), 0),
                ("maps/cave0.map".to_owned(), 2),
            ],
            ..Evidence::default()
        };
        let rows = evaluate(&p, &index, &e);
        assert!(
            !rows[0].detail.contains("did not ask"),
            "{}",
            rows[0].detail
        );
        assert!(
            rows[1]
                .detail
                .contains("did not ask for was loaded after probe 2: `cave0`"),
            "{}",
            rows[1].detail
        );
        assert!(!rows[1].detail.contains("`town`"), "{}", rows[1].detail);
    }

    fn fight_step(kind: &'static str) -> StepPlan {
        let mut s = input_step(kind, 1);
        s.probe = Some(2);
        s.fight = Some((4, None, false));
        s.sent = "attack `a.esm:000009` (object 77, hex 1 elevation 0), then fight".to_owned();
        s.target = Some((77, "a.esm:000009".to_owned()));
        s.command = Some(3);
        s
    }

    fn fought(result: &str, killed: Vec<u64>) -> Evidence {
        let mut e = Evidence::default();
        e.fights.insert(
            4,
            Fight {
                result: result.to_owned(),
                ticks: 90,
                rounds: 2,
                player_hp: 30,
                killed,
            },
        );
        e.probes.insert(1, read_at(150, 0, 20100, 0x2));
        e.probes.insert(2, read_at(150, 0, 20100, 0x2));
        e
    }

    #[test]
    fn a_fight_in_slices_reads_as_one() {
        let row = |result: &str, hp, killed: Vec<u64>| Fight {
            result: result.to_owned(),
            ticks: 4,
            rounds: 1,
            player_hp: hp,
            killed,
        };
        let slices = |result| crate::story::play::Slices {
            rows: vec![5, 9, 12, 20],
            rounds: 3,
            ticks: 70,
            result,
            killed: vec![78, 79],
        };
        let base: BTreeMap<u64, Fight> = [
            (2, row("won", 41, vec![1])),
            (5, row("timeout", 41, vec![])),
            (9, row("timeout", 12, vec![77])),
            (12, row("won", 30, vec![78])),
        ]
        .into();
        let mut fights = base.clone();
        assert_eq!(join_slices(&mut fights, &slices(None)), Some(12));
        assert_eq!(
            fights[&12],
            Fight {
                result: "won".to_owned(),
                ticks: 70,
                rounds: 3,
                player_hp: 30,
                killed: vec![77, 78, 79],
            }
        );
        // What the looks found stands before the engine's word, and without
        // either he ran out of time.
        for (found, word) in [
            (Some("ended"), "ended"),
            (Some(crate::story::play::fight::THROWN_OUT), "thrown_out"),
            (None, "timeout"),
        ] {
            let mut fights = base.clone();
            fights.remove(&12);
            assert_eq!(join_slices(&mut fights, &slices(found)), Some(9));
            assert_eq!(fights[&9].result, word);
        }
        let mut fights = base.clone();
        fights.insert(20, row("no_combat", 0, vec![]));
        assert_eq!(join_slices(&mut fights, &slices(Some("won"))), Some(20));
        assert_eq!(fights[&20].result, "died");
        assert_eq!(join_slices(&mut BTreeMap::new(), &slices(None)), None);
        // The row carries the engine's verdict and what he did.
        let index = index_of_towns();
        let mut s = fight_step("fight");
        s.sliced = true;
        let mut e = fought("won", vec![77]);
        let plan = plan(vec![s]);
        let text = |e: &Evidence| {
            let rows = evaluate(&plan, &index, e);
            (rows[0].verdict, rows[0].detail.clone())
        };
        assert_eq!(text(&e).0, Verdict::Fail, "not played");
        e.played.insert(
            1,
            Played {
                ok: true,
                detail: "2 of `pill` used".to_owned(),
            },
        );
        let (verdict, said) = text(&e);
        assert_eq!(verdict, Verdict::Pass, "{said}");
        assert!(said.contains("1 killed; 2 of `pill` used"), "{said}");
        e.fights.get_mut(&4).unwrap().player_hp = 0;
        assert_eq!(text(&e).0, Verdict::Fail);
    }

    #[test]
    fn a_fight_that_left_the_map_fails_naming_the_map() {
        let index = index_of_towns();
        let s = fight_step("fight");
        let mut e = fought("won", Vec::new());
        e.probes.insert(2, read_at(151, 0, 18002, 0x2));
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(
            text.contains("the fight left the map") && text.contains("`bar`"),
            "{text}"
        );
        // On the same map it passes as it did, in honest words.
        e.probes.insert(2, read_at(150, 0, 20100, 0x2));
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(
            text.contains("over, nobody killed") && !text.starts_with("won"),
            "{text}"
        );
        let e = fought("won", vec![5]);
        assert!(
            fight_step_row(&s, 4, None, false, &index, &e)
                .1
                .starts_with("won (no foe of the player left; no target named): 2 rounds")
        );
        let e = fought("no_combat", Vec::new());
        let (v, text) = fight_step_row(&s, 4, Some(FIGHT_ALIVE), false, &index, &e);
        assert_eq!(v, Verdict::Pass);
        assert!(
            text.contains("no combat began (no enemy present)"),
            "{text}"
        );
        // Without the probe reads, only the fight's own row.
        let mut e = fought("won", vec![5]);
        e.probes.clear();
        assert_eq!(
            fight_step_row(&s, 4, None, false, &index, &e).0,
            Verdict::Pass
        );
    }

    #[test]
    fn a_fight_is_won_only_when_its_target_is_dead() {
        let index = index_of_towns();
        let foe = |may_live| {
            Some(super::super::plan::Foe {
                id: 77,
                reference: "a.esm:000009".to_owned(),
                may_live,
            })
        };
        for kind in ["fight", "attack"] {
            let mut s = fight_step(kind);
            s.foe = foe(false);
            let row =
                |s: &StepPlan, expect, e: &Evidence| fight_step_row(s, 4, expect, false, &index, e);
            // The engine says won, others died, the target stands.
            let e = fought("won", vec![5, 6]);
            for expect in [None, Some("won"), Some(FIGHT_ALIVE)] {
                let (v, text) = row(&s, expect, &e);
                assert_eq!(v, Verdict::Fail, "{text}");
                assert!(
                    text.contains("ended, target alive (`a.esm:000009`): 2 rounds")
                        && text.contains("wanted the target dead")
                        && !text.contains("won"),
                    "{text}"
                );
            }
            let (v, text) = row(&s, None, &fought("won", vec![5, 77]));
            assert_eq!(v, Verdict::Pass, "{text}");
            assert!(text.contains("won: 2 rounds"), "{text}");
            // Others are left, but the target is dead.
            assert_eq!(row(&s, None, &fought("ended", vec![77])).0, Verdict::Pass);
            // No combat began and the target was never killed.
            let quiet = fought("no_combat", vec![]);
            assert_eq!(row(&s, Some(FIGHT_ALIVE), &quiet).0, Verdict::Fail);
            // An earlier fight killed it; a later one does not count.
            for (record, verdict) in [(2, Verdict::Pass), (9, Verdict::Fail)] {
                let mut e = quiet.clone();
                e.fights.insert(
                    record,
                    Fight {
                        killed: vec![77],
                        ..e.fights[&4].clone()
                    },
                );
                assert_eq!(row(&s, Some(FIGHT_ALIVE), &e).0, verdict, "record {record}");
            }
            // A result asked for that leaves it alive by itself.
            assert_eq!(row(&s, Some("no_combat"), &quiet).0, Verdict::Pass);
            // The scenario says that it may live: named, not failed.
            s.foe = foe(true);
            let (v, text) = row(&s, None, &e);
            assert_eq!(v, Verdict::Pass, "{text}");
            assert!(text.contains("ended, target alive"), "{text}");
            // The player's death fails all the same.
            let mut dead = fought("died", vec![]);
            dead.fights.get_mut(&4).unwrap().player_hp = 0;
            assert_eq!(row(&s, None, &dead).0, Verdict::Fail);
        }
    }

    #[test]
    fn a_refused_attack_sequence_is_a_refusal_not_a_miss() {
        let index = index_of_towns();
        let s = fight_step("attack");
        let mut e = fought("no_combat", vec![]);
        // The request (record 3) passed; the engine said afterwards that
        // it could not play the attack.
        e.sequence_refusals
            .insert(3, "attack sequence refused: Art(19595275)".to_owned());
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(
            text.contains("refused the attack sequence (attack sequence refused: Art(19595275))")
                && text.contains("no art"),
            "{text}"
        );
        // One that came after another action is not this step's.
        e.sequence_refusals.clear();
        e.sequence_refusals
            .insert(9, "attack sequence refused: Art(1)".to_owned());
        let (_, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert!(!text.contains("sequence"), "{text}");
        // Read from the engine's lines: the last action before it.
        let lines = [
            r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":3,"op":"attack","outcome":"done"},"target":"t"}"#,
            r#"{"level":"WARN","fields":{"message":"world diagnostic","error":"attack sequence refused: Art(7)"},"target":"t"}"#,
            r#"{"level":"INFO","fields":{"message":"bot outcome","command_id":5,"op":"fight","outcome":"done"},"target":"t"}"#,
        ];
        let e = read(&lines.map(str::to_owned).join("\n"), Some(0), false);
        assert_eq!(
            e.sequence_refusals.get(&3).map(String::as_str),
            Some("attack sequence refused: Art(7)")
        );
        assert_eq!(e.sequence_refusals.len(), 1);
        // Counted with the fight the attack began, a record of the same step.
        assert_eq!(e.refused_attacks, [(5, 1)].into());
        // A fight's own come before its outcome.
        let lines = [
            lines[0],
            lines[2].replace("5", "4").leak(),
            lines[1],
            lines[1],
            lines[2],
        ];
        let e = read(&lines.map(str::to_owned).join("\n"), Some(0), false);
        assert_eq!(e.refused_attacks, [(5, 2)].into());
    }

    /// A fight in which not one round left his weapon while the engine
    /// refused attacks tells nothing of the weapon: the row fails.
    #[test]
    fn a_fight_of_refused_shots_alone_fails() {
        let index = index_of_towns();
        let mut s = fight_step("fight");
        (s.before, s.probe) = (Some(1), Some(2));
        let row = |refused: u32, after: i32| {
            let mut e = fought("won", vec![77]);
            e.refused_attacks.insert(4, refused);
            for (n, rounds) in [(1, 5), (2, after)] {
                let p = e.probes.entry(n).or_default();
                (p.complete, p.hand) = (true, Some((563, rounds)));
            }
            fight_step_row(&s, 4, None, false, &index, &e)
        };
        let (v, text) = row(3, 5);
        assert_eq!(v, Verdict::Fail, "{text}");
        assert!(
            text.contains("refused attacks 3") && text.contains("no round of the 5"),
            "{text}"
        );
        // Somebody else's, or some of his.
        let (v, text) = row(3, 4);
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(text.contains("refused attacks 3"), "{text}");
        assert_eq!(row(0, 5).0, Verdict::Pass);
    }

    #[test]
    fn an_attack_row_says_which_weapon_hit_what() {
        let mut index = index_of_towns();
        index.items.insert("a.esm:000042".to_owned(), 77);
        let mut s = fight_step("attack");
        s.number = 5;
        s.hand = Some(3);
        let mut e = fought("won", vec![77]);
        let read = |text: &str| Played {
            ok: true,
            detail: text.to_owned(),
        };
        e.played.insert(5, read("left;77;0"));
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(
            text.starts_with(
                "attack `a.esm:000009` (object 77, hex 1 elevation 0), with the left hand's \
                 weapon `a.esm:000042` (PID 77), primary attack (hit mode 0): "
            ),
            "{text}"
        );
        assert!(text.contains("1 killed"), "{text}");
        e.probes.get_mut(&1).unwrap().hand = Some((77, 12));
        e.probes.get_mut(&2).unwrap().hand = Some((77, 9));
        let (_, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert!(
            text.ends_with("; ammunition loaded: 12 before, 9 after"),
            "{text}"
        );
        e.probes.get_mut(&1).unwrap().hand = Some((0, 0));
        let (_, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert!(
            !text.contains("ammunition"),
            "an empty hand has none: {text}"
        );
        e.played.insert(5, read("right;-;4"));
        let (_, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert!(
            text.contains("with the right hand empty (a punch, hit mode 4): "),
            "{text}"
        );
        // No read, or a look that failed: the step says so and fails.
        e.played.insert(
            5,
            Played {
                ok: false,
                detail: "no look".to_owned(),
            },
        );
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(text.contains("could not be read: no look"), "{text}");
        e.played.clear();
        assert_eq!(
            fight_step_row(&s, 4, None, false, &index, &e).0,
            Verdict::Fail
        );
    }

    #[test]
    fn an_attack_fails_clearly_where_its_target_or_the_engine_says_no() {
        let index = index_of_towns();
        let s = fight_step("attack");
        let object = |found, flags| ObjectRead {
            found,
            pid: 0x0100_0001,
            flags,
            elevation: 0,
            hex: 20_104,
        };
        let mut e = fought("won", vec![77]);
        e.probes
            .get_mut(&1)
            .unwrap()
            .objects
            .insert(77, object(true, 0));
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(text.starts_with("attack `a.esm:000009`"), "{text}");
        // Absent, hidden.
        e.probes
            .get_mut(&1)
            .unwrap()
            .objects
            .insert(77, object(false, 0));
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(text.contains("absent"), "{text}");
        e.probes
            .get_mut(&1)
            .unwrap()
            .objects
            .insert(77, object(true, FLAG_HIDDEN));
        let (_, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert!(text.contains("hidden"), "{text}");
        // Refused: out of reach.
        e.probes
            .get_mut(&1)
            .unwrap()
            .objects
            .insert(77, object(true, 0));
        e.outcomes.insert(
            3,
            Outcome {
                op: "attack".to_owned(),
                refused: Some("Range, at 3 AP".to_owned()),
                ended: None,
                stood: None,
                storey: None,
                map: None,
            },
        );
        let (v, text) = fight_step_row(&s, 4, None, false, &index, &e);
        assert_eq!(v, Verdict::Fail);
        assert!(
            text.contains("refused the attack") && text.contains("out of reach"),
            "{text}"
        );
        e.outcomes.get_mut(&3).unwrap().refused = Some("the input gate is shut".to_owned());
        assert!(
            fight_step_row(&s, 4, None, false, &index, &e)
                .1
                .contains("the input gate is shut")
        );
    }

    #[test]
    fn a_walk_is_not_needed_where_the_player_already_stands_on_the_world_map() {
        let index = index_of_towns();
        let mut e = Evidence::default();
        // An earlier plain walk took the grid: the before press reads the
        // world map's screen, and nothing changes after.
        e.probes.insert(1, read_at(150, 0, 20300, 0x1));
        e.probes.insert(2, read_at(150, 0, 20300, 0x1));
        let (v, text) = walk_row(&walked(1, 2, None), &index, &e).unwrap();
        assert_eq!(v, Verdict::Pass, "{text}");
        assert!(text.contains("already stands"), "{text}");
        // A grid to a map is not excused by a screen of the world map.
        assert_eq!(
            walk_row(&walked(1, 2, Some("bar")), &index, &e).unwrap().0,
            Verdict::Fail
        );
        // On the map before, and still on it after: it fails.
        e.probes.insert(1, read_at(150, 0, 20100, 0x2));
        e.probes.insert(2, read_at(150, 0, 20100, 0x2));
        assert_eq!(
            walk_row(&walked(1, 2, None), &index, &e).unwrap().0,
            Verdict::Fail
        );
    }

    #[test]
    fn teleports_of_exits_are_counted_in_the_shortcuts_line() {
        let row = |kind: &str, teleports: usize| Row {
            step: "s".to_owned(),
            kind: kind.to_owned(),
            verdict: Verdict::Done,
            detail: String::new(),
            teleports,
        };
        assert_eq!(
            shortcut_line(&[row("exit", 0), row("travel_area", 0), row("walk", 0)]),
            "shortcuts: none (a played run)\n"
        );
        assert_eq!(
            shortcut_line(&[row("exit", 1), row("travel_area", 2), row("walk", 0)]),
            "shortcuts: 3 of 3 steps (exit teleport 3)\n"
        );
        assert_eq!(
            shortcut_line(&[row("teleport", 0), row("exit", 1)]),
            "shortcuts: 2 of 2 steps (exit teleport 1, teleport 1)\n"
        );
    }

    #[test]
    fn probe_labels_name_the_first_step_reading_each_press() {
        let mut a = step(1, None);
        a.probe = Some(1);
        a.label = " 1 first".to_owned();
        let mut b = step(2, None);
        b.probe = Some(1);
        let mut c = step(3, None);
        c.probe = Some(2);
        c.label = " 3 third".to_owned();
        let labels = probe_labels(&plan(vec![a, b, c]));
        assert_eq!(labels[&1], "1 first");
        assert_eq!(labels[&2], "3 third");
    }

    #[test]
    fn a_live_run_hears_the_probe_layer_and_the_refusals() {
        assert_eq!(
            live_line(&line("story-probe: look 1 end")),
            Some(LiveLine::Probe("look 1 end".to_owned()))
        );
        assert_eq!(live_line(&line("mojave: story-probe is no prefix")), None);
        assert_eq!(live_line("not json, a bot outcome"), None);
        let outcome = |outcome: &str| {
            serde_json::json!({"fields": {
                "message": "bot outcome", "command_id": 7, "op": "use_skill",
                "outcome": outcome, "reason": "far"
            }})
            .to_string()
        };
        assert_eq!(
            live_line(&outcome("done")),
            Some(LiveLine::Answered(7, None))
        );
        assert_eq!(
            live_line(&outcome("refused")),
            Some(LiveLine::Answered(7, Some("far".to_owned())))
        );
        let played = Played::from(Err::<String, _>("no".to_owned()));
        assert!(!played.ok && played.detail == "no");
    }
    /// Simulated health: the blows and the places where one would have
    /// killed, each at the end of its step.
    #[test]
    fn simulated_health_lists_the_obstacles_by_step() {
        let line = |m: &str| {
            format!(
                r#"{{"level":"INFO","fields":{{"message":{}}}}}"#,
                serde_json::json!(m)
            )
        };
        let end = |id: u64| {
            format!(
                r#"{{"level":"INFO","fields":{{"message":"fight finished","command_id":{id},"player_hp":40}}}}"#
            )
        };
        let log = [
            line("story-probe: hit|Guard|12|Minigun|30|40|1|19501|7"),
            line("story-probe: lethal|Guard|50|bare|18|40|2|19501|7"),
            line("story-probe: hit|Guard|50|bare|18|40|2|19501|7"),
            line("story-probe: down|19501"),
            // A blow only tried out: no obstacle.
            line("story-probe: lethal|Guard|99|bare|40|40|3|19501|7"),
            end(7),
            line("story-probe: hit|Turret|5|bare|40|40|1|100|7"),
            end(9),
        ]
        .join("\n");
        let e = read(&log, Some(0), false);
        assert_eq!(e.obstacles.len(), 1);
        let o = &e.obstacles[0];
        assert_eq!(
            (
                o.by.as_str(),
                o.damage,
                o.weapon.as_str(),
                o.hp,
                o.turn,
                o.command
            ),
            ("Guard", 50, "bare", 18, 2, 7)
        );
        let at: Vec<u64> = e.hits.iter().map(|h| h.command).collect();
        assert_eq!(at, [7, 7, 9]);
    }
}
