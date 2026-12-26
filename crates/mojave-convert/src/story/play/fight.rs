//! A fight in which the player heals himself (contracts 13.8, `heal_below`).
//!
//! The engine's `fight` command heals at its own mark only, and cut into
//! slices it calls its shots at the head (each slice draws anew). So the
//! turns are played here, as a player plays them who clicks: heal below the
//! mark, a plain shot at the nearest enemy he can see and hit, closer when
//! the shot is poor, another weapon when this one is empty, the turn's end.
//! Input and the actions a click runs, nothing else.

use std::collections::{BTreeMap, BTreeSet};

use emit::look::{Critter, LEFT_HAND, Look, PLAYER, Place, RIGHT_HAND, Vitals, mode};
use serde_json::{Value, json};
use vault_formats::geometry::HexGrid;

use super::{
    BUSY, Done, FightMode, Hands, INVENTORY, Item, KICK_MODE, Opening, POLL, PUNCH_MODE, SLOT_1,
    SLOT_2,
};

/// The result of a fight that ended because he left the map in it.
pub const THROWN_OUT: &str = "thrown_out";
/// A fight in which no shot of his counted is a fault of the scene.
pub const ALL_REFUSED: &str = "the engine refused every shot of the player (the figure shows no \
     weapon: open and close the inventory after the weapon is in the hand)";
/// A fight in which nothing goes on: the rest of the scenario is not played.
pub const HUNG: &str = "the fight is stuck";
/// More turns than this that no look saw, and the row is void.
const MAX_HIDDEN: usize = 3;
/// A chance (percent) below which he steps closer, points allowing.
const POOR: i32 = 20;
/// What a hex of distance takes from the chance.
const PER_HEX: i32 = 4;
/// The most steps closer of a turn for a better chance.
const STEPS: u32 = 3;
/// The most actions of a turn: one that goes nowhere ends.
const DEEDS: u32 = 40;
/// Ticks after an action of his, and between looks at the others' turns.
const SETTLE: u32 = 10;
const OTHERS: u32 = 5;
/// Openings of the inventory tried in a turn he is hurt in.
const OPENINGS: u32 = 3;
/// How often an action waits for an animation to end, [`SETTLE`] ticks each:
/// the others' last attack may still play far into his turn.
const PATIENCE: u32 = 80;
/// Milliseconds in which nobody's place, points or turn changes before the
/// fight counts as stuck: 900 ticks. The longest seen in a fight that went
/// on is 536 (the others' last throws, at the start of his turn).
const QUIET: u64 = 900 * 16;
/// Milliseconds a mode may last that no fight has (a dialogue or a screen
/// over it) before the fight counts as stuck: 400 ticks.
const ODD: u64 = 400 * 16;
/// Turns without a shot after which he walks all the way.
const IDLE: u32 = 2;

/// Milliseconds in which the hit point counter of the bar rolls to a new
/// value, shared out over its steps (SPEC-014 3.21).
const ROLL: u32 = 250;

/// Ticks in which the counter of the bar rolls from one value to another. The
/// game is blocked for so long, and a click made meanwhile is lost. A step
/// waits `250 / (change + 1)` ms, a unit takes three of them, a carry into the
/// tens two more and one into the hundreds two more still; a wait is counted
/// as whole ticks of 16 ms, which is never too short.
fn rolling(from: i32, to: i32) -> u32 {
    let change = from.abs_diff(to);
    let carries = |unit: i32| (from.min(to) / unit).abs_diff(from.max(to) / unit);
    let waits = 3 * change + 2 * carries(10) + 2 * carries(100);
    // Two more: the use itself, and the first tick after the roll.
    if change == 0 {
        0
    } else {
        waits * (ROLL / (change + 1)).div_ceil(16).max(1) + 2
    }
}

/// What the row says of the fight.
#[derive(Debug, Default)]
struct Tale {
    /// Used, and in which turn with what effect.
    used: i32,
    healed: Vec<String>,
    /// His hit points at the start of each turn, `?` for one no look saw.
    turns: Vec<String>,
    hidden: usize,
    /// The chance of each shot, and whether it hit.
    shots: Vec<(i32, bool)>,
    called: usize,
    /// Those the engine took back: rolled, and no point of his spent.
    refused: usize,
    /// What else he did, by its word.
    deeds: BTreeMap<&'static str, u32>,
    /// Enemies seen alive, and the teams of those that went for him.
    foes: BTreeSet<u32>,
    teams: BTreeSet<i32>,
    killed: BTreeSet<u32>,
    /// How often he changed the storey in it.
    storeys: u32,
    /// The rounds his weapons fired, and what each held at the last look.
    fired: i32,
    loaded: BTreeMap<u32, i32>,
}

impl Tale {
    fn told(&self, item: Option<&Item>, mode: Option<FightMode>) -> String {
        let mut text = match item {
            Some(item) => format!("{} of {item} used", self.used),
            None => "no healing asked for".to_owned(),
        };
        if !self.healed.is_empty() {
            text.push_str(&format!(" ({})", self.healed.join("; ")));
        }
        if let Some(mode) = mode {
            text.push_str(&format!("; {} mode only", mode.name()));
            if !mode.unarmed() || self.fired > 0 {
                text.push_str(&format!(", {} rounds fired", self.fired));
            }
        }
        if !self.shots.is_empty() {
            let n = self.shots.len();
            let hits = self.shots.iter().filter(|(_, hit)| *hit).count();
            let sum: i32 = self.shots.iter().map(|(chance, _)| chance).sum();
            text.push_str(&format!(
                "; {n} shots, {hits} hits, mean chance {:.1} %",
                f64::from(sum) / n as f64
            ));
            if self.called > 0 {
                text.push_str(&format!(", {} of them called", self.called));
            }
            if self.refused > 0 {
                text.push_str(&format!(", refused {} of {n}", self.refused));
            }
        }
        if mode.is_some() && self.shots.is_empty() && !self.turns.is_empty() {
            text.push_str("; he made no attack");
        }
        for (deed, n) in &self.deeds {
            text.push_str(&format!("; {deed} {n}"));
        }
        if self.storeys > 0 {
            text.push_str(&format!(
                "; changes of storey in the fight {}",
                self.storeys
            ));
        }
        if !self.turns.is_empty() {
            let turns = self.turns.join(", ");
            text.push_str(&format!("; HP at the start of his turns: {turns}"));
        }
        if self.hidden > 0 {
            text.push_str(&format!("; {} turns no look saw", self.hidden));
        }
        if self.hidden > MAX_HIDDEN {
            text.push_str(": VOID");
        }
        text
    }

    fn did(&mut self, deed: &'static str) {
        *self.deeds.entry(deed).or_default() += 1;
    }

    /// Keeps what a look says of the shots and the enemies.
    fn note(&mut self, look: &Look) {
        for (weapon, rounds) in look.held.values() {
            let before = self.loaded.insert(*weapon, *rounds).unwrap_or(*rounds);
            self.fired += (before - rounds).max(0);
        }
        for shot in &look.shots {
            self.shots.push((shot.chance, shot.hit));
            self.called += usize::from(!UNCALLED.contains(&shot.part));
        }
        for foe in enemies(look) {
            self.foes.insert(foe.id);
            if foe.opponent == look.place.id {
                self.teams.insert(foe.team);
            }
        }
        for body in look.critters.iter().filter(|c| c.dead) {
            if self.foes.contains(&body.id) {
                self.killed.insert(body.id);
            }
        }
    }

    /// Whether nobody who went for him, and none of their side, stands. A
    /// look shows his storey alone: once he has changed it, everybody who
    /// went for him must have been seen dead.
    fn won(&self, look: &Look) -> bool {
        (self.storeys == 0 || self.foes.is_subset(&self.killed))
            && !look
                .critters
                .iter()
                .any(|c| !c.dead && (self.foes.contains(&c.id) || self.teams.contains(&c.team)))
    }
}

/// The game mode bits a fight on a map has.
const FIGHT: i32 = mode::MAP | mode::COMBAT | mode::TURN;

/// The body parts the engine names for a shot that called none: the torso,
/// or none.
const UNCALLED: [i32; 2] = [3, 8];

/// What he knows of the fight from his own shots.
#[derive(Debug, Default)]
struct Fighter {
    /// The only mode of the weapon he attacks with, if one is asked for.
    mode: Option<(FightMode, BTreeSet<u32>)>,
    /// Whom he attacks before any other while he can, and the hand named.
    first: Option<u32>,
    hand: Option<i32>,
    /// The action points of his last shot.
    cost: Option<i32>,
    /// His points before the shot sent last, its target and distance.
    sent: Option<(i32, u32, i32)>,
    /// By target: the chance of the last shot at it and its distance.
    chances: BTreeMap<u32, (i32, i32)>,
    /// No weapon he carries is loaded.
    fists: bool,
    /// The weapons (object ids) he has looked for a better one than.
    searched: BTreeSet<u32>,
    /// Why the engine refused his last attack.
    refused: Option<String>,
    /// Turns that ended without a shot, in a row.
    idle: u32,
}

/// One turn of his.
#[derive(Debug, Default)]
struct Turn {
    openings: u32,
    steps: u32,
    deeds: u32,
    shot: bool,
    marched: bool,
    /// He asked to end combat.
    asked: bool,
    over: bool,
    /// Targets the engine refused from where he stands.
    skip: BTreeSet<u32>,
}

/// Whether another weapon came into his hand.
enum Swap {
    Done,
    /// He carries none that is loaded.
    None,
    /// The inventory did not open: too few points.
    Short,
}

fn distance(a: i32, b: i32) -> i32 {
    HexGrid::lattice_distance(a, b).unwrap_or(i32::MAX)
}

/// The living critters in the fight against him, nearest first, then by
/// object id: those of other teams whose opponent is he or one of his own,
/// and those of their team who have an opponent too. Nobody else is a target.
fn enemies(look: &Look) -> Vec<Critter> {
    let place = look.place;
    let (own, others): (Vec<&Critter>, Vec<&Critter>) = look
        .critters
        .iter()
        .filter(|c| !c.dead)
        .partition(|c| c.team == place.team);
    let own: BTreeSet<u32> = own.iter().map(|c| c.id).chain([place.id]).collect();
    let after_him = |c: &Critter| c.opponent != 0 && own.contains(&c.opponent);
    let teams: BTreeSet<i32> = others
        .iter()
        .filter(|c| after_him(c))
        .map(|c| c.team)
        .collect();
    let mut found: Vec<Critter> = others
        .into_iter()
        .filter(|c| !c.hidden && c.hex >= 0)
        .filter(|c| after_him(c) || (c.opponent != 0 && teams.contains(&c.team)))
        .copied()
        .collect();
    found.sort_by_key(|c| (distance(place.hex, c.hex), c.id));
    found
}

/// Whether one of his own stands in the line to `to`.
fn friend_in_line(look: &Look, to: i32) -> bool {
    // Screen centres, the rows stretched until all six neighbours of a hex
    // are as far from it as from one another (32).
    let at = |hex: i32| {
        let [x, y] = HexGrid::default().hex_center(hex).ok()?;
        Some([x as f64, y as f64 * (768.0_f64.sqrt() / 12.0)])
    };
    let Some((a, b)) = at(look.place.hex).zip(at(to)) else {
        return false;
    };
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = along[0].hypot(along[1]);
    look.critters
        .iter()
        .filter(|c| !c.dead && c.team == look.place.team && c.hex != to)
        .filter_map(|c| at(c.hex))
        .any(|p| {
            let off = [p[0] - a[0], p[1] - a[1]];
            let ahead = (off[0] * along[0] + off[1] * along[1]) / length;
            let aside = (off[0] * along[1] - off[1] * along[0]).abs() / length;
            ahead > 0.0 && ahead < length && aside < 16.0
        })
}

/// The free hexes within `reach` of him that are nearer to `to`, the
/// nearest first.
fn nearer(look: &Look, to: i32, reach: i32) -> Vec<i32> {
    let from = look.place.hex;
    let taken: BTreeSet<i32> = look
        .critters
        .iter()
        .filter(|c| !c.dead)
        .map(|c| c.hex)
        .collect();
    let mut seen = BTreeSet::from([from]);
    let mut rim = vec![from];
    for _ in 0..reach {
        rim = rim
            .iter()
            .flat_map(|hex| (0..6u8).filter_map(move |o| HexGrid::neighbor(*hex, o).ok().flatten()))
            .filter(|hex| seen.insert(*hex))
            .collect();
    }
    let mut found: Vec<i32> = seen
        .into_iter()
        .filter(|hex| !taken.contains(hex) && distance(*hex, to) < distance(from, to))
        .collect();
    found.sort_by_key(|hex| (distance(*hex, to), *hex));
    found
}

/// Whether the engine refused an action only because something still plays.
fn playing(why: &str) -> bool {
    why.contains(BUSY) || why.contains("still playing")
}

/// Whether he has less than `below` percent of his most hit points.
fn under(below: u32, points: &Vitals) -> bool {
    i64::from(points.hit_points) * 100 < i64::from(points.most) * i64::from(below)
}

fn points(look: &Look) -> Result<Vitals, String> {
    look.vitals
        .ok_or_else(|| "his hit points were not read".to_owned())
}

/// The active hand's flag, and the other's.
fn hands_of(look: &Look) -> (i32, i32) {
    if look.hand == 0 {
        (LEFT_HAND, RIGHT_HAND)
    } else {
        (RIGHT_HAND, LEFT_HAND)
    }
}

/// The hit mode that is `mode` with what the active hand holds, or why it
/// cannot be. `single`: the PIDs of the weapons that have only the first.
fn asked_mode(look: &Look, mode: FightMode, single: &BTreeSet<u32>) -> Result<u8, String> {
    let held = look.slots.get(&hands_of(look).0).copied();
    match (mode, held) {
        (FightMode::Punch, None) => Ok(PUNCH_MODE),
        (FightMode::Kick, None) => Ok(KICK_MODE),
        (FightMode::Punch | FightMode::Kick, Some(pid)) => Err(format!(
            "PID {pid} in his hand: a {} needs an empty one",
            mode.name()
        )),
        (_, None) => Err(format!(
            "no weapon in his hand for the {} mode asked for",
            mode.name()
        )),
        (FightMode::Secondary, Some(pid)) if single.contains(&pid) => {
            Err(format!("PID {pid} in his hand has no secondary mode"))
        }
        _ => Ok(super::hand_mode(
            look.hand,
            held,
            mode == FightMode::Secondary,
        )),
    }
}

/// Whether the mode asks for the hand that is not active: the one named (0
/// left, 1 right), or an empty one for a punch or a kick.
fn other_hand(look: &Look, mode: FightMode, named: Option<i32>) -> bool {
    match named {
        Some(hand) => hand != look.hand,
        None => mode.unarmed() && look.slots.contains_key(&hands_of(look).0),
    }
}

impl Hands<'_> {
    /// Plays a fight to its end, his turns as the module says and the
    /// others' at their own pace. `max_ticks` bounds the looks at it.
    pub(super) fn fight(
        &mut self,
        heal: Option<&(u32, Item)>,
        mode: Option<&(FightMode, BTreeSet<u32>)>,
        opening: Option<&Opening>,
        max_ticks: u32,
        wait_for_combat: u32,
    ) -> Done {
        self.slices = super::Slices::default();
        let mut tale = Tale::default();
        let start = self.log.now();
        let opened = match (opening, mode) {
            (Some(opening), Some(mode)) => self.open(opening, mode, &mut tale),
            _ => Ok(()),
        };
        let fighter = Fighter {
            mode: mode.cloned(),
            first: opening.map(|o| o.target.id),
            hand: opening.and_then(|o| o.hand),
            ..Fighter::default()
        };
        let done = opened
            .and_then(|()| self.fight_on(heal, fighter, max_ticks, wait_for_combat, &mut tale));
        // The engine's own word on how he stands; it plays nothing.
        let id = self.log.bot(crate::story::plan::alive_query());
        self.slices.rows.push(id);
        self.slices.ticks = u32::try_from((self.log.now() - start) / 16).unwrap_or(u32::MAX);
        self.slices.killed = tale.killed.iter().map(|id| u64::from(*id)).collect();
        let text = tale.told(heal.map(|(_, item)| item), mode.map(|(m, _)| *m));
        let done = done.and_then(|()| {
            if tale.refused > 0 && tale.refused == tale.shots.len() {
                return Err(ALL_REFUSED.to_owned());
            }
            // Who asks for a mode asks what it does: one lost shot spoils it.
            if let Some((mode, _)) = mode.filter(|_| tale.refused > 0) {
                return Err(format!(
                    "the engine refused {} of his {} shots in the {} mode",
                    tale.refused,
                    tale.shots.len(),
                    mode.name()
                ));
            }
            if let (Some((mode, _)), true) = (mode, opening.is_some() && tale.shots.is_empty()) {
                return Err(format!("he made no {} attack", mode.name()));
            }
            if let Some((mode, _)) = mode.filter(|(m, _)| m.unarmed() && tale.fired > 0) {
                return Err(format!("a weapon fired where he was to {}", mode.name()));
            }
            Ok(())
        });
        // One who dies in it leaves the same account.
        match done {
            Ok(()) => Ok(text),
            Err(why) => Err(format!("{why}; {text}")),
        }
    }

    /// Takes the hand the mode asks for and attacks whom the step names, as
    /// a click in attack mode does: combat begins. In a fight that runs
    /// already his turns do both.
    fn open(
        &mut self,
        opening: &Opening,
        (mode, single): &(FightMode, BTreeSet<u32>),
        tale: &mut Tale,
    ) -> Result<(), String> {
        let mut look = self.look()?;
        if look.mode & mode::COMBAT != 0 {
            return Ok(());
        }
        if other_hand(&look, *mode, opening.hand) {
            self.change_hands(&look, *mode)?;
            look = self.look()?;
        }
        let hit_mode = asked_mode(&look, *mode, single)?;
        // What his weapons hold before the first shot.
        tale.note(&look);
        let target = opening.target.id;
        let attack = json!({"op": "attack", "target": target, "hit_mode": hit_mode});
        match self.act(attack)? {
            None => {
                tale.foes.insert(target);
                Ok(())
            }
            Some(why) => Err(format!("the engine refused the attack: {why}")),
        }
    }

    /// Makes the other hand the active one, as a player does; a punch or a
    /// kick needs that one empty.
    fn change_hands(&mut self, look: &Look, mode: FightMode) -> Result<(), String> {
        let (active, other) = hands_of(look);
        if let (true, Some(second)) = (mode.unarmed(), look.slots.get(&other)) {
            let first = look
                .slots
                .get(&active)
                .map_or("nothing".to_owned(), |pid| format!("PID {pid}"));
            return Err(format!(
                "{first} in his hand and PID {second} in the other: a {} needs an empty one",
                mode.name()
            ));
        }
        self.log.key("KeyB");
        if self.until(2 * POLL, |l| l.hand != look.hand)?.1 {
            Ok(())
        } else {
            Err("the other hand did not become the active one".to_owned())
        }
    }

    fn fight_on(
        &mut self,
        heal: Option<&(u32, Item)>,
        mut fighter: Fighter,
        max_ticks: u32,
        wait_for_combat: u32,
        tale: &mut Tale,
    ) -> Result<(), String> {
        let mut turn = Turn::default();
        // The number of the last turn of his that was looked at.
        let mut seen: Option<i32> = None;
        // Where the look before found him.
        let mut stood: Option<Place> = None;
        let (mut waited, mut looks, mut fought) = (0, 0, false);
        // Since when a mode that no fight has is seen.
        let mut odd: Option<u64> = None;
        // What was last seen, and since when.
        let mut quiet = (0, None);
        loop {
            let look = self.look()?;
            tale.note(&look);
            // Under the game menu time stands still and nothing he does goes
            // through: an Escape before the fight, on no screen, opened it.
            if look.mode & mode::MENU != 0 {
                self.shut_menu()?;
                tale.did("game menu found open and closed");
                continue;
            }
            let points = points(&look)?;
            let before = *stood.get_or_insert(look.place);
            let away = look.place.map != before.map;
            if fought && (away || look.mode & mode::WORLD_MAP != 0) {
                self.slices.result = Some(THROWN_OUT);
                return Ok(());
            }
            // Stairs keep him on the map, and the engine's fight goes on.
            if fought && look.place.elevation != before.elevation {
                tale.storeys += 1;
            }
            stood = Some(look.place);
            if look.mode & mode::COMBAT == 0 {
                // One who falls to the blow that opens it leaves no fight.
                if fought || !tale.killed.is_empty() {
                    let won = tale.won(&look);
                    self.slices.result = Some(if won { "won" } else { "ended" });
                    return Ok(());
                }
                if waited >= wait_for_combat {
                    return Ok(());
                }
                self.log.ticks(2);
                waited += 2;
                continue;
            }
            fought = true;
            let strange = look.mode & !FIGHT;
            if strange == 0 {
                odd = None;
            } else if self.log.now() - *odd.get_or_insert(self.log.now()) > ODD {
                return Err(format!(
                    "{HUNG}: for more than {} ticks something else is open over it (game mode \
                     {:#x}, {strange:#x} of it no fight's)",
                    ODD / 16,
                    look.mode
                ));
            }
            let now = Some((look.mode, points, look.place, look.critters.clone()));
            if quiet.1 != now {
                quiet = (self.log.now(), now);
            } else if self.log.now() - quiet.0 > QUIET {
                let why = fighter.refused.as_deref().unwrap_or("none");
                return Err(format!(
                    "{HUNG}: nobody did anything for {} ticks, in {} turn (game mode {:#x}, the \
                     engine's last refusal: {why})",
                    QUIET / 16,
                    if look.mode & mode::TURN == 0 {
                        "the others'"
                    } else {
                        "his"
                    },
                    look.mode
                ));
            }
            looks += 1;
            if looks >= max_ticks {
                return Ok(());
            }
            if look.mode & mode::TURN == 0 {
                self.log.ticks(OTHERS);
                continue;
            }
            let new = points.turns - *seen.get_or_insert(points.turns - 1);
            if new > 0 {
                seen = Some(points.turns);
                for _ in 1..new {
                    tale.turns.push("?".to_owned());
                    tale.hidden += 1;
                }
                tale.turns.push(points.hit_points.to_string());
                self.slices.rounds += u64::from(new.unsigned_abs());
                fighter.idle = if turn.shot { 0 } else { fighter.idle + 1 };
                fighter.sent = None;
                turn = Turn::default();
            }
            if points.hit_points <= 0 {
                return Err("his hit points read 0 in his own turn".to_owned());
            }
            tale.refused += usize::from(fighter.learn(&look, points));
            if let Some((below, item)) = heal
                && under(*below, &points)
                && turn.openings < OPENINGS
                && look.count(PLAYER, item.pid) > 0
            {
                turn.openings += 1;
                let (n, after) = self.heal(item, *below)?;
                let number = tale.turns.len();
                if n > 0 {
                    // One opening a turn.
                    turn.openings = OPENINGS;
                    tale.used += n;
                    tale.healed.push(format!(
                        "turn {number}: {n}, HP {} to {}, AP {} to {}",
                        points.hit_points,
                        after.hit_points,
                        points.action_points,
                        after.action_points
                    ));
                } else if turn.openings == OPENINGS {
                    tale.healed.push(format!(
                        "turn {number}: the inventory did not open at {} AP",
                        points.action_points
                    ));
                }
                fighter.sent = None;
                self.log.ticks(SETTLE);
                continue;
            }
            self.deed(&look, points, &mut fighter, &mut turn, tale)?;
            self.log.ticks(SETTLE);
        }
    }

    /// Does the next thing of his turn.
    fn deed(
        &mut self,
        look: &Look,
        points: Vitals,
        fighter: &mut Fighter,
        turn: &mut Turn,
        tale: &mut Tale,
    ) -> Result<(), String> {
        turn.deeds += 1;
        if turn.deeds > 10 * DEEDS {
            let why = fighter.refused.as_deref().unwrap_or("no reason given");
            return Err(format!(
                "{HUNG}: his turn does not end (last refusal: {why})"
            ));
        }
        if turn.over || turn.deeds > DEEDS {
            // Sent once: again later it could end his next turn.
            self.log.bot(json!({"op": "end_turn"}));
            return Ok(());
        }
        let mut foes = enemies(look);
        // Whom he attacked may not have turned on him yet.
        if tale.shots.is_empty()
            && let Some(first) = look
                .critters
                .iter()
                .find(|c| !c.dead && Some(c.id) == fighter.first)
            && foes.iter().all(|foe| foe.id != first.id)
        {
            foes.push(*first);
        }
        let Some(nearest) = foes.first() else {
            // Nobody goes for him: he asks to end the fight, once a turn.
            turn.over = true;
            if !turn.asked {
                turn.asked = true;
                self.act(json!({"op": "end_combat"}))?;
            }
            return Ok(());
        };
        let target = foes
            .iter()
            .filter(|foe| Some(foe.id) == fighter.first)
            .chain(&foes)
            .find(|foe| !turn.skip.contains(&foe.id) && !friend_in_line(look, foe.hex));
        let Some(foe) = target else {
            // None he can hit from here.
            let far = fighter.idle >= IDLE;
            return self.closer(look, nearest, if far { None } else { Some(3) }, turn, tale);
        };
        let away = distance(look.place.hex, foe.hex);
        let poor = fighter
            .chances
            .get(&foe.id)
            .is_some_and(|(chance, at)| chance - PER_HEX * (away - at) < POOR);
        let left = fighter.cost.is_some_and(|cost| points.action_points > cost);
        if poor && left && away > 1 && turn.steps < STEPS && self.step(look, foe.hex, 1)? {
            turn.steps += 1;
            tale.did("steps for a better chance");
            return Ok(());
        }
        let flag = hands_of(look).0;
        let held = look.slots.get(&flag).copied();
        let asked = fighter.mode.clone();
        let unarmed = asked.as_ref().is_some_and(|(mode, _)| mode.unarmed());
        if let Some((mode, _)) = &asked
            && other_hand(look, *mode, fighter.hand)
        {
            return self.change_hands(look, *mode);
        }
        let mode = match &asked {
            Some((mode, _)) if fighter.fists && !unarmed => {
                return Err(format!(
                    "no weapon in his hand for the {} mode asked for",
                    mode.name()
                ));
            }
            Some((mode, single)) => asked_mode(look, *mode, single)?,
            None if fighter.fists => PUNCH_MODE,
            None => super::hand_mode(look.hand, held, false),
        };
        let weapon = look.held.get(&flag).map(|(id, _)| *id);
        let refused = self.act(json!({"op": "attack", "target": foe.id, "hit_mode": mode}))?;
        let Some(why) = refused else {
            fighter.sent = Some((points.action_points, foe.id, away));
            turn.shot = true;
            if mode == PUNCH_MODE && !unarmed {
                tale.did("punches among them");
            }
            return Ok(());
        };
        fighter.refused = Some(why.clone());
        let is = |word: &str| why.contains(word);
        if is("ActionPoints") {
            turn.over = true;
        } else if is("NoAmmunition") {
            let Some(weapon) = weapon else {
                fighter.fists = true;
                return Ok(());
            };
            match self.act(json!({"op": "reload", "weapon": weapon}))? {
                None => tale.did("reloads"),
                Some(why) if why.contains("no ammunition") => match self.other_weapon(look)? {
                    Swap::Done => {
                        tale.did("changes of weapon (empty)");
                        fighter.chances.clear();
                    }
                    Swap::None => fighter.fists = true,
                    Swap::Short => turn.over = true,
                },
                Some(_) => turn.over = true,
            }
        } else if is("Range") {
            if !fighter.fists && !unarmed && fighter.searched.insert(weapon.unwrap_or(0)) {
                match self.other_weapon(look)? {
                    Swap::Done => {
                        tale.did("changes of weapon (too short)");
                        fighter.chances.clear();
                        return Ok(());
                    }
                    Swap::None => {}
                    Swap::Short => {
                        fighter.searched.remove(&weapon.unwrap_or(0));
                        turn.over = true;
                        return Ok(());
                    }
                }
            }
            return self.closer(look, foe, Some(3), turn, tale);
        } else if is("CrippledArm") {
            if fighter.fists || unarmed || mode == PUNCH_MODE {
                turn.over = true;
            }
            fighter.fists = true;
        } else if is("input locked") {
            // Something still plays: no deed of his. One that never ends
            // is a stuck fight ([`QUIET`]).
            turn.deeds -= 1;
        } else {
            // Something stands between, or the target is gone.
            turn.skip.insert(foe.id);
        }
        Ok(())
    }

    /// Goes nearer to `foe`, at most `reach` hexes or, without one, as far
    /// as his points go; a turn that finds no way ends.
    fn closer(
        &mut self,
        look: &Look,
        foe: &Critter,
        reach: Option<i32>,
        turn: &mut Turn,
        tale: &mut Tale,
    ) -> Result<(), String> {
        if let Some(reach) = reach
            && self.step(look, foe.hex, reach)?
        {
            tale.did("moves to reach one");
            turn.skip.clear();
            return Ok(());
        }
        // The way round, which the engine finds.
        if !std::mem::replace(&mut turn.marched, true) {
            let mut beside: Vec<i32> = (0..6u8)
                .filter_map(|o| HexGrid::neighbor(foe.hex, o).ok().flatten())
                .collect();
            beside.sort_by_key(|hex| (distance(*hex, look.place.hex), *hex));
            if self.go(look, &beside)? {
                tale.did("moves to reach one");
                turn.skip.clear();
                return Ok(());
            }
        }
        turn.over = true;
        Ok(())
    }

    fn step(&mut self, look: &Look, to: i32, reach: i32) -> Result<bool, String> {
        let ways = nearer(look, to, reach);
        self.go(look, &ways[..ways.len().min(6)])
    }

    /// Walks to the first of `ways` that moves him, and waits until he
    /// stands.
    fn go(&mut self, look: &Look, ways: &[i32]) -> Result<bool, String> {
        for hex in ways {
            if self
                .act(json!({"op": "walk", "hex": hex, "run": false}))?
                .is_some()
            {
                continue;
            }
            let mut at = look.place.hex;
            for _ in 0..20 {
                self.log.ticks(2 * SETTLE);
                let now = self.look()?.place.hex;
                if now == at {
                    break;
                }
                at = now;
            }
            if at != look.place.hex {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Sends an action a click runs, again while the player is busy; why
    /// the engine refused it, if it did.
    fn act(&mut self, action: Value) -> Result<Option<String>, String> {
        let mut tries = 0;
        loop {
            let id = self.log.bot(action.clone());
            self.log.ticks(1);
            self.flush()?;
            let why = self.engine.answer(id).flatten();
            let Some(busy) = why.as_deref().filter(|why| playing(why)) else {
                return Ok(why);
            };
            if tries == PATIENCE {
                return Err(format!(
                    "{HUNG}: the engine took none of his actions for {} ticks ({busy})",
                    tries * (SETTLE + 1)
                ));
            }
            tries += 1;
            self.log.ticks(SETTLE);
        }
    }

    /// Takes the next loaded weapon he carries: the other hand's, else the
    /// first in the inventory's list, into the active hand.
    fn other_weapon(&mut self, look: &Look) -> Result<Swap, String> {
        let (other, slot) = if look.hand == 0 {
            (RIGHT_HAND, SLOT_1)
        } else {
            (LEFT_HAND, SLOT_2)
        };
        if look.held.get(&other).is_some_and(|(_, rounds)| *rounds > 0) {
            self.log.key("KeyB");
            if self.until(2 * POLL, |l| l.hand != look.hand)?.1 {
                return Ok(Swap::Done);
            }
        }
        self.log.key("KeyI");
        let (_, open) = self.until(4 * POLL, |l| l.mode & mode::INVENTORY != 0)?;
        if !open {
            return Ok(Swap::Short);
        }
        let found = self.examine(&INVENTORY, &mut 0, |e| {
            e.weapon && e.rounds > 0 && !e.equipped()
        });
        let row = match found {
            Ok((row, _)) => row,
            Err(why) => {
                self.closed(mode::INVENTORY, Err(why))?;
                return Ok(Swap::None);
            }
        };
        if let Some(from) = row {
            self.log.click(from.0, from.1, Some(slot));
            self.log.ticks(3);
        }
        self.closed(mode::INVENTORY, Ok(String::new()))?;
        self.shut_menu()?;
        Ok(if row.is_some() {
            Swap::Done
        } else {
            Swap::None
        })
    }

    /// Opens the inventory in his turn and uses `item` while he is `hurt`:
    /// how many, and his points once the screen is closed. None when the
    /// engine does not open it (too few action points).
    fn heal(&mut self, item: &Item, below: u32) -> Result<(i32, Vitals), String> {
        self.enabled()?;
        self.log.key("KeyI");
        let (mut look, open) = self.until(4 * POLL, |l| l.mode & mode::INVENTORY != 0)?;
        if !open {
            return Ok((0, points(&look)?));
        }
        let mut used = 0;
        let mut done = Ok(String::new());
        while under(below, &points(&look)?) && look.count(PLAYER, item.pid) > 0 {
            if let Err(why) = self.menu_use(&look, item) {
                done = Err(why);
                break;
            }
            // The arrow back to the hand, for the next look down the list.
            self.log.button("Right", true);
            self.log.button("Right", false);
            let next = self.look()?;
            if next.count(PLAYER, item.pid) >= look.count(PLAYER, item.pid) {
                done = Err(format!("{item} was used but is still carried"));
                break;
            }
            used += 1;
            // The counter rolls to the new value, and the click on the arrow
            // above was lost in it: after the roll it is made again. Without
            // this the next look down the list found nothing.
            let (was, is) = (points(&look)?, points(&next)?);
            let roll = rolling(was.hit_points, is.hit_points);
            if roll > 0 && under(below, &is) && next.count(PLAYER, item.pid) > 0 {
                self.log.ticks(roll);
                self.log.button("Right", true);
                self.log.button("Right", false);
            }
            look = next;
        }
        self.closed(mode::INVENTORY, done)?;
        // The Escape that closes the screen also opens the game menu, and
        // no action goes through under it.
        self.shut_menu()?;
        let look = self.look()?;
        Ok((used, points(&look)?))
    }
}

impl Fighter {
    /// Learns from his last shot: what it cost and the chance it had. True
    /// for one the engine took back: a shot whose animation his figure
    /// lacks is rolled, and then neither harms nor costs a point.
    fn learn(&mut self, look: &Look, points: Vitals) -> bool {
        let Some((before, target, away)) = self.sent else {
            return false;
        };
        if points.action_points < before {
            self.cost = Some(before - points.action_points);
        }
        if let Some(shot) = look.shots.iter().rfind(|s| s.target == target) {
            self.chances.insert(target, (shot.chance, away));
            self.sent = None;
            return points.action_points == before;
        }
        false
    }
}
